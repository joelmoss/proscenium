# frozen_string_literal: true

require 'test_helper'

class Proscenium::ImporterTest < ActiveSupport::TestCase
  before do
    Proscenium::Importer.reset
    Proscenium::Resolver.reset
  end

  let(:subject) { Proscenium::Importer }

  def published
    if Proscenium.flyrail?
      with_flyrail_production({}) do
        Proscenium::Flyrail::Publication.write
        Proscenium::Manifest.load!
        yield
      end
    else
      Proscenium::Builder.compile
      Proscenium::Manifest.load!
      yield
    end
  ensure
    Proscenium.config.output_path.rmtree
  end

  describe '.import' do
    test 'single file' do
      subject.import '/app/views/layouts/application.js'

      assert_equal({ '/app/views/layouts/application.js' => {} }, subject.imported)
    end

    test 'js imports css when pre-compiled' do
      Proscenium.config.precompile = Set[
        './app/components/css_module_import.js',
        './app/components/css_module_import.module.css'
      ]
      published do
        subject.import '/app/components/css_module_import.js'
        names = subject.imported.keys
        if Proscenium.flyrail?
          assets = subject.javascript_assets(names.first)
          assert_match(/\.mjs\z/, assets.src)
          assert_match(/\.css\z/, assets.stylesheet)
        else
          assert_match(%r{^/assets/app/components/css_module_import-\$[A-Z0-9]{8}\$\.js$},
                       names.first)
          assert_match(%r{^/assets/app/components/css_module_import-\$[A-Z0-9]{8}\$\.css$},
                       names.last)
        end
      end
    end

    it 'passes additional kwargs' do
      subject.import '/app/views/layouts/application.js', name: 'bob'

      assert_equal({
                     '/app/views/layouts/application.js' => { name: 'bob' }
                   }, subject.imported)
    end

    it 'concatanates multiple calls' do
      subject.import '/app/views/layouts/application.js'
      subject.import '/app/views/layouts/application.css'

      assert_equal({
                     '/app/views/layouts/application.js' => {},
                     '/app/views/layouts/application.css' => {}
                   }, subject.imported)
    end

    it 'deduplicates paths' do
      subject.import '/app/views/layouts/application.js'
      subject.import '/app/views/layouts/application.js'

      assert_equal({ '/app/views/layouts/application.js' => {} }, subject.imported)
    end

    # The suffix is a pure function of the file's path, and this runs once per class name a view
    # emits, so it must not be rebuilt every time the same module is imported.
    it 'builds the css module suffix once per file, however often it is imported' do
      # The memo lasts the life of the process, so an earlier test may already have filled it for
      # this file, and then nothing would be counted.
      Proscenium::Importer::SUFFIXES.clear

      calls = 0
      original = Proscenium::Utils.method(:css_module_suffix)
      Proscenium::Utils.define_singleton_method(:css_module_suffix) do |path|
        calls += 1
        original.call(path)
      end

      digests = Array.new(5) { subject.import('/lib/css_modules/basic2.module.css') }

      assert_equal 1, digests.uniq.size
      assert_equal 1, calls
    ensure
      Proscenium::Utils.define_singleton_method(:css_module_suffix, original)
    end

    # A URL has no file on disk, so `abs_path` comes back empty. The class-name suffix used to be
    # built from a path under Rails.root that could not exist, and with no path at all it raised
    # `ArgumentError: different prefix`.
    it 'imports a remote css module, which has no file' do
      digest = subject.import('https://cdn.example/x.module.css')

      assert_match(/\A[0-9a-f]{8}_https/, digest)
      assert_equal Proscenium::Utils.css_module_digest('https://cdn.example/x.module.css'),
                   subject.imported['https://cdn.example/x.module.css'][:digest]
    end

    # A gem on another drive than the app - RubyInstaller's gems on C:, the app on D: - has no
    # path relative to Rails.root, and relative_path_from raised, so every view using one of its
    # CSS modules failed. esbuild falls back to the absolute path for the stylesheet's class
    # names, so the suffix has to be built from that too.
    #
    # A relative path stands in for the other drive, because it is the one input
    # relative_path_from rejects on every platform: it needs both sides absolute, or both
    # relative. A real drive letter would not do, since a checkout can be on the same drive.
    it 'builds the suffix from the whole path when it has no form relative to the app' do
      Proscenium::Importer::SUFFIXES.clear
      elsewhere = 'gems/widgets/x.module.css'
      original = Proscenium::Resolver.method(:resolve)
      Proscenium::Resolver.define_singleton_method(:resolve) do |*, **|
        [nil, '/node_modules/@rubygems/widgets/x.module.css', elsewhere]
      end

      if Proscenium.flyrail?
        digest = Proscenium::Utils.css_module_digest('/node_modules/@rubygems/widgets/x.module.css')
        expected = "#{digest}_node_modules-_rubygems-widgets-x-module"
      else
        expected = "#{Proscenium::Utils.css_module_digest(elsewhere)}_gems-widgets-x-module"
      end
      assert_equal expected, subject.import('@rubygems/widgets/x.module.css')
    ensure
      Proscenium::Resolver.define_singleton_method(:resolve, original)
    end

    it 'tells two remote css modules apart' do
      refute_equal subject.import('https://cdn.example/a.module.css'),
                   subject.import('https://cdn.example/b.module.css')
    end

    it 'imports @rubygems/* runtime files' do
      subject.import '@rubygems/proscenium/runtime/bun.js'

      assert_equal({ '/node_modules/@rubygems/proscenium/runtime/bun.js' => {} },
                   subject.imported)
    end
  end

  describe '.import with Flyrail in production' do
    it 'raises for a local file that was not precompiled, and imports nothing' do
      with_flyrail_production({ flyrail: true }) do
        %w[x.js x.css x.module.css].each do |name|
          file = Rails.root.join('app', name).to_s
          error = assert_raises(Proscenium::Error) { subject.import file }
          assert_includes error.message, "/app/#{name}"
        end
      end

      assert_empty subject.imported
    end

    it 'imports the output of an app file, a gem file and a package' do
      gem_file = Proscenium.root.join('lib/proscenium/runtime/bun.js').to_s
      # What the compiler answers for a package: its key is the specifier, its entry is by URL.
      Proscenium::Resolver.resolved['pkg/x.js'] =
        ['pkg/x.js', '/node_modules/pkg/x.js', Rails.root.join('node_modules/pkg/x.js').to_s]

      with_flyrail_production({ flyrail: true,
                                '/app/x.js' => ['/assets/x-1.js'],
                                '@rubygems/proscenium/runtime/bun.js' => ['/assets/bun-1.js'],
                                '/node_modules/pkg/x.js' => ['/assets/pkg-1.js'] }) do
        [Rails.root.join('app/x.js').to_s, gem_file, 'pkg/x.js'].each { subject.import it }
      end

      assert_equal %w[/assets/x-1.js /assets/bun-1.js /assets/pkg-1.js], subject.imported.keys
    end

    it 'imports remote files as they are' do
      urls = %w[https://cdn.example/x.js //cdn.example/x.css https://cdn.example/x.module.css]
      with_flyrail_production({ flyrail: true }) { urls.each { subject.import it } }

      assert_equal urls, subject.imported.keys
    end
  end

  # Public: apps call these to write their own tags.
  describe '.each_stylesheet and .each_javascript' do
    before do
      subject.import Rails.root.join('app/views/a.css').to_s
      subject.import Rails.root.join('app/views/a.js').to_s, type: :module
    end

    it 'yields each stylesheet and, with delete: true, removes it from the imports' do
      yielded = []
      subject.each_stylesheet(delete: true) { |path, options| yielded << [path, options] }

      assert_equal [['/app/views/a.css', {}]], yielded
      assert_equal ['/app/views/a.js'], subject.imported.keys
    end

    it 'yields each script and, with delete: true, removes it from the imports' do
      yielded = []
      subject.each_javascript(delete: true) { |path, options| yielded << [path, options] }

      assert_equal [['/app/views/a.js', { type: :module }]], yielded
      assert_equal ['/app/views/a.css'], subject.imported.keys
    end

    it 'keeps the imports by default' do
      subject.each_stylesheet { |_path, _options| nil }
      subject.each_javascript { |_path, _options| nil }

      assert_equal ['/app/views/a.css', '/app/views/a.js'], subject.imported.keys
    end
  end

  describe '.sideload' do
    context 'js and css' do
      it 'sideloads' do
        mock_files 'app/views/user.rb', 'app/views/user.js', 'app/views/user.css' do
          subject.sideload Rails.root.join('app/views/user.rb')
        end

        assert_equal({
                       '/app/views/user.js' => {},
                       '/app/views/user.css' => {}
                     }, subject.imported)
      end
    end

    # A sideload passes an absolute file system path, but imports are keyed by URL path, so a
    # repeat sideload missed the duplicate check and fired `sideload.proscenium` again.
    it 'sideloads the first JS match once, however often it is sideloaded' do
      events = []
      subscriber = ActiveSupport::Notifications.subscribe('sideload.proscenium') do |*, payload|
        events << payload[:identifier]
      end

      mock_files 'app/views/user.rb', 'app/views/user.tsx', 'app/views/user.js' do
        2.times { subject.sideload Rails.root.join('app/views/user.rb') }
      end

      assert_equal ['/app/views/user.tsx'], events
      assert_equal({ '/app/views/user.tsx' => {} }, subject.imported)
    ensure
      ActiveSupport::Notifications.unsubscribe(subscriber)
    end

    it 'sideloads a css module once, however often it is sideloaded' do
      events = []
      subscriber = ActiveSupport::Notifications.subscribe('sideload.proscenium') do |*, payload|
        events << payload[:identifier]
      end

      digests = Array.new(2) do
        subject.sideload_css_module Rails.root.join('lib/css_modules/basic2.rb')
      end

      assert_equal ['/lib/css_modules/basic2.module.css'], events
      assert_equal 1, digests.uniq.size
    ensure
      ActiveSupport::Notifications.unsubscribe(subscriber)
    end

    # Value: protects=repeat sideload of a pre-compiled css module is keyed by its manifest path;
    # fails_when=the dedup check or store uses the un-resolved or non-manifest path again;
    # why_new=the other sideload tests only see un-compiled URL paths, where input and key agree;
    # seam=none
    it 'sideloads a pre-compiled css module once, keyed by its manifest path' do
      Proscenium.config.precompile = Set['./lib/css_modules/basic2.module.css']
      published do
        events = []
        subscriber = ActiveSupport::Notifications.subscribe('sideload.proscenium') do |*, payload|
          events << payload[:identifier]
        end

        digests = Array.new(2) do
          subject.sideload_css_module Rails.root.join('lib/css_modules/basic2.rb')
        end

        assert_equal 1, events.size
        assert_equal Proscenium::Manifest['/lib/css_modules/basic2.module.css'].first, events.first
        assert_equal events, subject.imported.keys
        assert_equal 1, digests.uniq.size
      ensure
        ActiveSupport::Notifications.unsubscribe(subscriber)
      end
    end

    # Public API: a component gem passes the Ruby file's absolute Pathname.
    it 'refuses a path that is not an absolute Pathname' do
      [Rails.root.join('app/views/user.rb').to_s, Pathname.new('app/views/user.rb')].each do |path|
        assert_raises(ArgumentError) { subject.sideload path }
      end
    end

    # proscenium-phlex imports each CSS module its class attributes resolved with `sideloaded: true`
    # after every render, so the notification must fire once per path, not per render.
    it 'notifies once for a path imported with sideloaded: true' do
      events = []
      subscriber = ActiveSupport::Notifications.subscribe('sideload.proscenium') do |*, payload|
        events << payload.slice(:identifier, :sideloaded)
      end

      2.times { subject.import '/app/views/layouts/application.js', sideloaded: true }

      assert_equal [{ identifier: '/app/views/layouts/application.js', sideloaded: true }], events
      assert_equal({ '/app/views/layouts/application.js' => {} }, subject.imported)
    ensure
      ActiveSupport::Notifications.unsubscribe(subscriber)
    end

    # proscenium-ui's Select sideloads its own file again with `lazy: true` after the component's
    # inheritance chain sideloaded it eagerly, and relies on the later options winning.
    it 'merges the options of a repeat sideload, notifying once' do
      events = []
      subscriber = ActiveSupport::Notifications.subscribe('sideload.proscenium') do |*, payload|
        events << payload[:identifier]
      end

      mock_files 'app/views/user.rb', 'app/views/user.jsx' do
        subject.sideload_js Rails.root.join('app/views/user.rb'), js: { type: 'module' }
        subject.sideload Rails.root.join('app/views/user.rb'), lazy: true
      end

      assert_equal ['/app/views/user.jsx'], events
      assert_equal({ '/app/views/user.jsx' => { js: { type: 'module' }, lazy: true } },
                   subject.imported)
    ensure
      ActiveSupport::Notifications.unsubscribe(subscriber)
    end

    # The stylesheet was imported as a plain file first, so its entry has no digest of its own.
    it 'computes a css module digest for a stylesheet already imported as a plain file' do
      subject.import 'pkg/one.module'
      digest = subject.import('pkg/one.module.css')

      assert_match(/\A[0-9a-f]{8}_/, digest)
    end

    context 'no js, no css' do
      it 'sideloads nothing' do
        mock_file 'app/views/user.rb' do
          Proscenium::Importer.sideload Rails.root.join('app/views/user.rb')
        end

        assert_nil subject.imported
      end
    end

    context 'no js' do
      it 'sideloads' do
        mock_files 'app/views/user.rb', 'app/views/user.css' do
          subject.sideload Rails.root.join('app/views/user.rb')
        end

        assert_equal({ '/app/views/user.css' => {} }, subject.imported)
      end
    end

    context '.module.css and .css' do
      it 'does not sideload css module' do
        mock_files 'app/views/user.rb', 'app/views/user.css', 'app/views/user.module.css' do
          subject.sideload Rails.root.join('app/views/user.rb')
        end

        assert_equal({ '/app/views/user.css' => {} }, subject.imported)
      end
    end
  end

  def mock_file(*paths)
    FakeFS.with_fresh do
      paths.each do |path|
        path = Rails.root.join(path)
        path.dirname.mkpath
        FileUtils.touch(path.to_s, noop: true)
      end

      yield
    end
  end
  alias mock_files mock_file
end
