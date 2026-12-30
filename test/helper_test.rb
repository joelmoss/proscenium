# frozen_string_literal: true

require 'test_helper'
class Proscenium::HelperTest < ActionDispatch::IntegrationTest
  # Assert against the actual tag, including its attributes, whether the URL is a single file,
  # a signed module or a verified group of stylesheets.
  def assert_asset(selector, **)
    if Proscenium.flyrail?
      selector = selector.sub(%r{"/app/views/[^"]+"}) do |quoted|
        path = quoted.delete('"')
        url = if path.end_with?('.js')
                Proscenium::Flyrail.module_url(path)
              else
                css_select('link[rel="stylesheet"]').map { it['href'] }.find do |href|
                  Proscenium::Flyrail::Sheets.verify(href)&.include?(path)
                end || path
              end
        %("#{url}")
      end
    end
    assert_dom selector, **
  end

  # Flyrail names classes by logical URL, esbuild by absolute path.
  def css_module_digest(url)
    path = Proscenium.flyrail? ? url : Rails.root.join(url.delete_prefix('/'))
    Proscenium::Utils.css_module_digest(path)
  end

  describe '#css_module' do
    it 'transforms class names beginning with @' do
      page = Capybara::Node::Simple.new(CssmHelperController.render(:index))

      hsh = css_module_digest('/app/views/layouts/cssm.module.css')
      assert page.has_css?("body[class^='body_#{hsh}']")

      hsh = css_module_digest('/app/views/cssm_helper/index.module.css')
      assert page.has_css?("h2[class^='view_#{hsh}']")

      hsh = css_module_digest('/app/views/cssm_helper/_partial.module.css')
      assert page.has_css?("div[class^='partial_#{hsh}'].world")
    end

    it 'accepts nested names, ignoring nil, false and blank names' do
      page = Capybara::Node::Simple.new(CssmHelperController.render(:index))

      hsh = css_module_digest('/app/views/cssm_helper/index.module.css')
      assert_match(/\Aview_#{hsh}_\S+ lead_#{hsh}_\S+\z/, page.find('p')[:class])
    end
  end

  # A tag helper given a source with no leading slash resolves it through the manifest, in the
  # manifest's own key space: `/app/...` for an app file, `@rubygems/...` for a gem's, and the
  # first output of the entry.
  describe '#compute_asset_path' do
    before do
      Proscenium::Manifest.manifest = {
        '/app/components/x.js' => ['/assets/app/components/x-AAA.js'],
        '/app/components/x.css' => ['/assets/app/components/x-CCC.css'],
        '@rubygems/gem1/x.js' => ['/assets/gem1/x-BBB.js', '/assets/gem1/x-BBB.css']
      }
    end

    after { Proscenium::Manifest.reset! }

    let(:helpers) { ActionController::Base.helpers }

    it 'returns the digested URL of an app javascript' do
      assert_includes helpers.javascript_include_tag('app/components/x'),
                      'src="/assets/app/components/x-AAA.js"'
    end

    it 'returns the digested URL of an app stylesheet' do
      assert_includes helpers.stylesheet_link_tag('app/components/x'),
                      'href="/assets/app/components/x-CCC.css"'
    end

    it "returns the first output of a gem's entry" do
      assert_includes helpers.javascript_include_tag('@rubygems/gem1/x'),
                      'src="/assets/gem1/x-BBB.js"'
    end

    it 'falls back to the path at the root when the manifest has no entry' do
      assert_includes helpers.javascript_include_tag('app/components/missing'),
                      'src="/app/components/missing.js"'
    end

    it "falls back to the gem's URL under /node_modules when the manifest has no entry" do
      assert_includes helpers.javascript_include_tag('@rubygems/gem1/missing'),
                      'src="/node_modules/@rubygems/gem1/missing.js"'
    end

    describe 'with Flyrail in production' do
      around do |test|
        with_flyrail_production({}) { test.call }
      end

      # Set here, as the outer `before` replaces whatever `around` sets.
      before do
        Proscenium::Manifest.manifest = { flyrail: true, '@rubygems/gem1/x.js' => ['/a.js'] }
      end

      it 'raises for a script or stylesheet that was not precompiled' do
        error = assert_raises(Proscenium::Error) { helpers.javascript_include_tag('app/missing') }
        assert_match(%r{/app/missing\.js.*config\.proscenium\.precompile}, error.message)
        assert_raises(Proscenium::Error) { helpers.stylesheet_link_tag('app/missing') }
      end

      it "returns the output of a gem's entry" do
        assert_includes helpers.javascript_include_tag('@rubygems/gem1/x'), 'src="/a.js"'
      end

      it 'leaves a remote URL and a file type it does not compile alone' do
        assert_includes helpers.javascript_include_tag('https://cdn.example/x.js'),
                        'src="https://cdn.example/x.js"'
        assert_includes helpers.javascript_include_tag('constants.rjs', extname: false),
                        'src="/constants.rjs"'
      end

      it 'leaves a file in the public directory alone' do
        file = Pathname.new(Rails.configuration.paths['public'].first)
                       .join("flyrail-public-#{Process.pid}.js")
        file.write('')

        assert_includes helpers.javascript_include_tag(file.basename.to_s),
                        "src=\"/#{file.basename}\""
      ensure
        file&.delete if file&.exist?
      end
    end
  end

  describe '#include_stylesheets' do
    it 'includes side loaded stylesheets' do
      get '/'

      assert_asset 'link[rel="stylesheet"][href="/app/views/layouts/bare.css"]'
      assert_asset 'link[rel="stylesheet"][href="/app/views/bare_pages/home.css"]'
    end
  end

  describe '#include_javascripts' do
    it 'includes side loaded javascripts' do
      get '/'

      assert_asset 'script[src="/app/views/layouts/bare.js"]'
      assert_asset 'script[src="/app/views/bare_pages/home.js"]'
    end

    # A UI gem's Select sideloads its own script `lazy: true`, to load it itself when needed: it
    # is imported, but no tag is written for it.
    it 'leaves out a javascript side loaded lazily' do
      lazy = -> { Proscenium::Importer.import '/app/views/layouts/bare.js', lazy: true }
      BarePagesController.before_action lazy
      get '/'

      assert_asset 'script[src="/app/views/bare_pages/home.js"]'
      assert_asset 'script[src="/app/views/layouts/bare.js"]', count: 0
    ensure
      BarePagesController.skip_before_action lazy
    end
  end

  describe '#include_assets' do
    it 'includes side loaded assets' do
      get '/include_assets'

      assert_asset 'link[rel="stylesheet"][href="/app/views/layouts/bare.css"]'
      assert_asset 'link[rel="stylesheet"][href="/app/views/bare_pages/include_assets.css"]'
      assert_asset 'script[src="/app/views/pages/_side.js"]'
      assert_asset 'script[src="/app/views/layouts/bare.js"]'
      assert_asset 'script[src="/app/views/bare_pages/include_assets.js"]'
    end
  end

  # A fragment request (e.g. phlex-rails id-based selective rendering) returns only a subtree with
  # no <head>, so there is no placeholder comment to replace. Proscenium instead prepends the side
  # loaded assets to the response body. phlex-rails 1.x sent `X-Fragment`; 2.x sends `X-Fragments`
  # — both must be honoured.
  describe 'fragment requests' do
    %w[X-Fragment X-Fragments].each do |header|
      context "with the #{header} header" do
        it 'prepends side loaded assets to the response body' do
          get '/include_assets', headers: { header => 'foo' }

          assert_asset 'link[rel="stylesheet"][href="/app/views/bare_pages/include_assets.css"]'
          assert_asset 'script[src="/app/views/bare_pages/include_assets.js"]'

          # Prepended, not injected at the placeholder: the placeholder comment survives and the
          # body opens with the asset tags.
          assert_includes @response.body, Proscenium::SideLoad::CSS_COMMENT
          assert @response.body.lstrip.start_with?('<link', '<script')
        end
      end
    end
  end

  describe '#sideload_assets' do
    context 'false in controller' do
      it 'does not include assets' do
        BarePagesController.sideload_assets false
        get '/'

        assert_not_includes @response.body, '<script'
        assert_not_includes @response.body, '<link'
      ensure
        BarePagesController.sideload_assets nil
      end
    end

    context 'proc in controller' do
      it 'does not include assets' do
        BarePagesController.sideload_assets proc { request.xhr? }
        get '/'

        assert_not_includes @response.body, '<script'
        assert_not_includes @response.body, '<link'
      ensure
        BarePagesController.sideload_assets nil
      end
    end

    # Evaluating a proc used to write its result back into the hash it came from - here the
    # controller's class attribute - so the proc ran once per process, and the first request's
    # answer became every later request's.
    context 'proc inside a hash in controller' do
      it 'evaluates the proc on every request' do
        BarePagesController.sideload_assets css: proc { params[:no_css].nil? }

        get '/?no_css=1'
        assert_dom 'link[rel="stylesheet"]:not([href$=".mjs.css"])', count: 0
        assert_kind_of Proc, BarePagesController.sideload_assets_options[:css]

        get '/'
        assert_asset 'link[rel="stylesheet"][href="/app/views/bare_pages/home.css"]'
      ensure
        BarePagesController.sideload_assets nil
      end
    end

    # A fragment request sets `preload_links_header: false` on each tag's options, which used to
    # be the controller's own `css:`/`js:` hash.
    context 'hash options in controller, and a fragment request' do
      it 'leaves the controller options as they were' do
        BarePagesController.sideload_assets css: { class: :foo }, js: { defer: true }

        get '/include_assets', headers: { 'X-Fragment' => 'foo' }

        assert_equal({ css: { class: :foo }, js: { defer: true } },
                     BarePagesController.sideload_assets_options)
      ensure
        BarePagesController.sideload_assets nil
      end
    end

    # The view template's own option used to live on the cached template object, so a render that
    # did not call `sideload_assets` inherited whatever the last render that did had set.
    context 'false in view template, then a render that does not set it' do
      it 'includes the view template assets again' do
        get '/include_assets?sideload_view_assets=false'
        assert_asset 'link[href="/app/views/bare_pages/include_assets.css"]', count: 0

        get '/include_assets'
        assert_asset 'link[rel="stylesheet"][href="/app/views/bare_pages/include_assets.css"]'
        assert_asset 'script[src="/app/views/bare_pages/include_assets.js"]'
      end
    end

    {
      'layout' => [:sideload_layout_assets, 'link[href="/app/views/layouts/bare.css"]'],
      'partial' => [:sideload_partial_assets, 'script[src="/app/views/pages/_side.js"]'],
      'partial layout' => [:sideload_partial_layout_assets,
                           'link[href="/app/views/pages/_side_layout.css"]']
    }.each do |kind, (param, selector)|
      context "false in #{kind}, then a render that does not set it" do
        it "includes the #{kind} assets again" do
          get "/include_assets?#{param}=false"
          assert_asset selector, count: 0

          get '/include_assets'
          assert_asset selector
        end
      end
    end

    # A proc was once only evaluated for view templates: the partial renderer's copy of the option
    # handling called `controller.instance_eval` with no `controller` in scope, so every proc
    # reaching a partial raised NameError. The proc test above uses `/`, whose view renders no
    # partials, which is why it never fired.
    context 'proc in controller, rendering partials' do
      it 'evaluates the proc against the controller for partials too' do
        BarePagesController.sideload_assets proc { true }
        get '/include_assets'

        assert_asset 'script[src="/app/views/pages/_side.js"]'
        assert_asset 'link[rel="stylesheet"][href="/app/views/pages/_side_layout.css"]'
      ensure
        BarePagesController.sideload_assets nil
      end
    end

    context 'css: false in controller' do
      it 'does not includes stylesheets' do
        BarePagesController.sideload_assets css: false
        get '/'

        assert_dom 'link[rel="stylesheet"]:not([href$=".mjs.css"])', count: 0
      ensure
        BarePagesController.sideload_assets nil
      end
    end

    context 'css: { class: :foo } in controller' do
      it 'sets attributes on stylesheets' do
        BarePagesController.sideload_assets css: { class: :foo }
        get '/'

        assert_asset 'link[rel="stylesheet"][href="/app/views/layouts/bare.css"][class="foo"]'
        assert_asset 'link[rel="stylesheet"][href="/app/views/bare_pages/home.css"][class="foo"]'
      ensure
        BarePagesController.sideload_assets nil
      end
    end

    context 'js: false in controller' do
      it 'does not includes javascripts' do
        BarePagesController.sideload_assets js: false
        get '/'

        assert_not_includes @response.body, '<script src="'
      ensure
        BarePagesController.sideload_assets nil
      end
    end

    context 'js: { defer: true } in controller' do
      it 'sets attributes on javascripts' do
        BarePagesController.sideload_assets js: { defer: true }
        get '/'

        assert_asset 'script[src="/app/views/layouts/bare.js"][defer="defer"]'
        assert_asset 'script[src="/app/views/bare_pages/home.js"][defer="defer"]'
      ensure
        BarePagesController.sideload_assets nil
      end
    end

    context 'false in controller; true in view template' do
      it 'excludes all except view template assets' do
        BarePagesController.sideload_assets false
        get '/include_assets?sideload_view_assets=true'

        assert_asset 'script[src="/app/views/bare_pages/include_assets.js"]'
        assert_asset 'link[rel="stylesheet"][href="/app/views/bare_pages/include_assets.css"]'
      ensure
        BarePagesController.sideload_assets nil
      end
    end

    context 'false in controller; true in partials' do
      it 'excludes all except partial assets' do
        BarePagesController.sideload_assets false
        get '/include_assets?sideload_partial_assets=true'

        assert_asset 'script[src="/app/views/pages/_side.js"]'
      ensure
        BarePagesController.sideload_assets nil
      end
    end

    context 'false in view template' do
      it 'does not include template view assets' do
        get '/include_assets?sideload_view_assets=false'

        assert_asset 'link[rel="stylesheet"][href="/app/views/pages/_side_layout.css"]'
        assert_asset 'link[rel="stylesheet"][href="/app/views/layouts/bare.css"]'
        assert_asset 'script[src="/app/views/pages/_side.js"]'
        assert_asset 'script[src="/app/views/layouts/bare.js"]'
      end
    end

    context 'false in layout template' do
      it 'does not include template layout assets' do
        get '/include_assets?sideload_layout_assets=false'

        assert_asset 'link[rel="stylesheet"][href="/app/views/pages/_side_layout.css"]'
        assert_asset 'link[rel="stylesheet"][href="/app/views/bare_pages/include_assets.css"]'
        assert_asset 'script[src="/app/views/pages/_side.js"]'
        assert_asset 'script[src="/app/views/bare_pages/include_assets.js"]'
      end
    end

    context 'false in partial' do
      it 'does not include partial assets' do
        get '/include_assets?sideload_partial_assets=false'

        assert_asset 'link[rel="stylesheet"][href="/app/views/pages/_side_layout.css"]'
        assert_asset 'link[rel="stylesheet"][href="/app/views/layouts/bare.css"]'
        assert_asset 'link[rel="stylesheet"][href="/app/views/bare_pages/include_assets.css"]'
        assert_asset 'script[src="/app/views/layouts/bare.js"]'
        assert_asset 'script[src="/app/views/bare_pages/include_assets.js"]'
      end
    end

    context 'false in partial layout' do
      it 'does not include partial layout assets' do
        get '/include_assets?sideload_partial_layout_assets=false'

        assert_asset 'link[rel="stylesheet"][href="/app/views/layouts/bare.css"]'
        assert_asset 'link[rel="stylesheet"][href="/app/views/bare_pages/include_assets.css"]'
        assert_asset 'script[src="/app/views/pages/_side.js"]'
        assert_asset 'script[src="/app/views/layouts/bare.js"]'
        assert_asset 'script[src="/app/views/bare_pages/include_assets.js"]'
      end
    end
  end
end
