# frozen_string_literal: true

require 'test_helper'
require 'tmpdir'

class Proscenium::FlyrailTest < ActiveSupport::TestCase
  let(:subject) { Proscenium::Flyrail }

  before { @saved = ENV.to_h }
  after { ENV.replace(@saved) }

  describe Proscenium::Flyrail::Settings do
    it 'reports incompatible options together before compiling anything' do
      config = Proscenium.config.dup
      config.bundle = config.code_splitting = false
      config.debug = true
      config.esbuild_source_maps = 'none'
      config.flyrail_source_maps = 'false'
      config.external = ['pkg/*/*.js']
      config.aliases = { react: nil }

      error = assert_raises(ArgumentError) { Proscenium::Flyrail::Settings.validate!(config) }
      names = %w[bundle code_splitting debug esbuild_source_maps flyrail_source_maps
                 external aliases]
      names.each do |name|
        assert_includes error.message, name
      end
    end
  end

  describe '.configuration' do
    it 'uses the actual Rails environment, custom ones included' do
      %w[test staging].each do |name|
        with_rails_env(name) do
          assert_equal name, configuration['environment']
          assert_equal [name], configuration['conditions']
        end
      end
    end

    it 'passes only declared variables that are set' do
      Proscenium.config.env_vars = [:USER_NAME, 'BLANK', 'UNSET', '', nil]
      ENV.update('USER_NAME' => 'joelmoss', 'BLANK' => '', 'UNDECLARED' => 'secret')
      ENV.delete('UNSET')

      assert_equal({ 'USER_NAME' => 'joelmoss', 'BLANK' => '' }, configuration['env_vars'])
    end

    it 'does not let a declared variable replace a built-in one' do
      Proscenium.config.env_vars = %w[RAILS_ENV NODE_ENV PRECOMPILED]
      ENV.update('NODE_ENV' => 'other', 'PRECOMPILED' => 'yes')

      assert_empty configuration['env_vars']
      assert_equal 'test', configuration['environment']
      refute configuration['precompiled']
    end

    it 'leaves ENV unchanged' do
      ENV['NODE_ENV'] = 'other'
      before = ENV.to_h
      configuration

      assert_equal before, ENV.to_h
    end

    it 'rejects a name that is not a JS identifier' do
      Proscenium.config.env_vars = ['FOO.BAR']

      error = assert_raises(ArgumentError) { configuration }
      assert_includes error.message, '"FOO.BAR"'
    end
  end

  if Proscenium.flyrail?
    it 'publishes pnpm entries under the names resolved by bare imports' do
      config = Proscenium.config
      saved = config.slice(:precompile, :output_path, :manifest_path)
      public_dir = Rails.root.join('public')
      Dir.mktmpdir('flyrail-pkg', public_dir) do |dir|
        config.precompile = %w[node_modules/pkg/index.js node_modules/pkg/one.module.css]
        config.output_path = Pathname(dir)
        config.manifest_path = config.output_path.join('.manifest.json')
        with_rails_env('production') do
          Proscenium::Flyrail::Publication.write
          Proscenium::Manifest.load!
          Proscenium::Importer.import('pkg')
          Proscenium::Importer.import('pkg/one.module.css')

          js, css = Proscenium::Importer.imported.keys
          assert_includes File.read(File.join(public_dir, js)), 'pkg/index.js'
          assert_includes File.read(File.join(public_dir, css)), 'pkg/one.module.css'
        end
      end
    ensure
      config.update(saved)
      Proscenium::Manifest.reset!
    end

    # Deploys often build in one directory and serve from another, such as in a Docker image.
    it 'publishes a manifest that reads the same from another root directory' do
      config = Proscenium.config
      saved = config.slice(:precompile, :output_path, :manifest_path)
      root = Rails.root
      Dir.mktmpdir('flyrail-moved', root.join('public')) do |dir|
        config.precompile = %w[lib/foo.js node_modules/@rubygems/gem1/lib/gem1/con*.js
                               @rubygems/gem1/styles.module.css node_modules/pkg/one.module.css
                               app/components/css_module_import.js]
        config.output_path = Pathname(dir)
        config.manifest_path = config.output_path.join('.manifest.json')
        with_rails_env('production') do
          Proscenium::Flyrail::Publication.write
          Proscenium::Manifest.load!
          built = Proscenium::Manifest.manifest

          %w[/lib/foo.js @rubygems/gem1/lib/gem1/console.js
             @rubygems/gem1/styles.module.css].each do |key|
            assert_path_exists root.join('public', built.fetch(key).first.delete_prefix('/'))
          end
          members, group = built.find { |key, _| key.is_a?(Array) && key[0] == :stylesheets }.last
          assert_equal 2, members.size
          [*members, group].each do |url|
            assert_path_exists root.join('public', url.delete_prefix('/'))
          end

          Proscenium::Importer.import('/app/components/css_module_import.js')
          Proscenium::Importer.each_javascript do |path, _|
            assets = Proscenium::Importer.javascript_assets(path)
            assert assets.module_script
            assert_path_exists root.join('public', assets.src.delete_prefix('/'))
            css = root.join('public', assets.stylesheet.delete_prefix('/')).read
            assert_includes css, 'css_module_import-module'
          end
          assert_predicate Proscenium::Importer, :js_imported?

          refute_includes config.manifest_path.read, root.to_s
          Rails.configuration.root = '/srv/moved'
          Proscenium::Manifest.load!
          assert_equal built, Proscenium::Manifest.manifest
        end
      end
    ensure
      Rails.configuration.root = root
      config.update(saved)
      Proscenium::Manifest.reset!
    end

    describe 'compiled constants' do
      it 'defines the built-in ones from Rails, whatever NODE_ENV says' do
        ENV['NODE_ENV'] = 'other'
        code = compile(<<~JS)
          console.log(proscenium.env.RAILS_ENV);
          console.log(proscenium.env.NODE_ENV);
          console.log(process.env.NODE_ENV);
        JS

        assert_equal 3, code.scan('console.log("test")').size, code
        assert_equal 'other', ENV.fetch('NODE_ENV')
      end

      it 'defines PRECOMPILED as a boolean' do
        source = 'console.log(proscenium.env.PRECOMPILED)'

        assert_match(/console\.log\((false|!1)\)/, compile(source))
        assert_match(/console\.log\((true|!0)\)/, compile(source, precompiled: true))
      end

      it 'writes a declared value as a string literal' do
        Proscenium.config.env_vars = ['LABEL']
        ENV['LABEL'] = %(a"b\\c\nd é)
        code = compile('console.log(proscenium.env.LABEL)')
        literal = code[/console\.log\((".*")\)/, 1]

        refute_nil literal, code
        assert_equal ENV.fetch('LABEL'), JSON.parse(literal)
      end

      it 'does not expose an undeclared variable' do
        ENV['UNDECLARED'] = 'do-not-expose'

        refute_includes compile('console.log(proscenium.env.UNDECLARED)'), 'do-not-expose'
      end
    end

    it 'selects package exports by the Rails environment and the proscenium condition' do
      name = "flyrail-conditions-#{Process.pid}"
      package = Rails.root.join('node_modules', name)
      package.mkpath
      %w[development test engine default].each { package.join("#{it}.js").write('export {}') }
      package.join('package.json').write(
        JSON.generate(name:, exports: {
                        './env' => { development: './development.js', test: './test.js',
                                     default: './default.js' },
                        './engine' => { proscenium: './engine.js', default: './default.js' }
                      })
      )

      assert_equal 'test.js', File.basename(subject.resolve("#{name}/env").last)
      assert_equal 'engine.js', File.basename(subject.resolve("#{name}/engine").last)
    ensure
      package&.rmtree if package&.exist?
    end
  end

  private

  def configuration(...) = JSON.parse(subject.configuration(0, ...))

  # Uses its own snapshot, because the shared one keeps the settings it was first made with.
  def compile(source, precompiled: false)
    subject.compiler
    file = Rails.root.join("lib/flyrail-env-#{Process.pid}.js")
    file.write(source)
    compiler = Proscenium::Flyrail::Compiler.new(subject.configuration(0, precompiled:))
    compiler.asset("/lib/#{file.basename}", stylesheet: false, map: false).first
  ensure
    file&.delete if file&.exist?
  end

  def with_rails_env(name)
    original = Rails.env
    Rails.env = name
    yield
  ensure
    Rails.env = original
  end
end
