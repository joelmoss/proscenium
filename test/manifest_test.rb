# frozen_string_literal: true

require 'test_helper'
require 'tmpdir'

class Proscenium::ManifestTest < ActiveSupport::TestCase
  # esbuild records absolute paths in the metafile in whatever form the platform produced. On
  # Windows that is backslashes, while everything `load!` matches them against - Rails.root, the
  # public path - is slash-form, so every prefix strip failed and the manifest ended up keyed by
  # full Windows paths. Nothing raised: lookups simply missed, and the app served the source path
  # instead of the digest URL it had just compiled.
  #
  # Written from a fixture rather than by compiling, so it runs on every platform: the conversion
  # is Windows-only, so `Gem.win_platform?` is the thing being varied.
  describe '.load! with a metafile written by Windows' do
    def write_manifest(entry_point, out_path)
      dir = Pathname.new(Dir.mktmpdir('manifest'))
      path = dir.join('.manifest.json')
      css = out_path.sub(/\.js\z/, '.css')
      path.write({ outputs: { out_path => { entryPoint: entry_point, cssBundle: css } } }.to_json)
      [dir, path]
    end

    around do |test|
      @dir, path = write_manifest(
        "#{Rails.root.to_s.tr('/', '\\')}\\app\\components\\x.js",
        "#{Rails.root.to_s.tr('/', '\\')}\\public\\assets\\app\\components\\x-$ABC123$.js"
      )
      orig = Proscenium.config.manifest_path
      Proscenium.config.manifest_path = path
      test.call
    ensure
      Proscenium.config.manifest_path = orig
      Proscenium::Manifest.reset!
      FileUtils.rm_rf(@dir) if @dir
    end

    it 'keys the entry point by its root-relative URL path' do
      as_platform(true) { Proscenium::Manifest.load! }

      assert_equal ['/assets/app/components/x-$ABC123$.js',
                    '/assets/app/components/x-$ABC123$.css'],
                   Proscenium::Manifest['/app/components/x.js']
    end

    # The same fixture without the conversion, which is what every platform saw before: the key
    # keeps the whole Windows path, so the lookup above finds nothing.
    it 'cannot key it at all when the paths are left in Windows form' do
      as_platform(false) { Proscenium::Manifest.load! }

      assert_nil Proscenium::Manifest['/app/components/x.js']
    end
  end

  it '.load! with no manifest file empties a manifest loaded before' do
    orig = Proscenium.config.manifest_path
    Proscenium.config.manifest_path = Pathname.new(Dir.tmpdir).join('no-such-dir/.manifest.json')
    Proscenium::Manifest.manifest = { '/x.js' => ['/assets/x.js'] }

    Proscenium::Manifest.load!
    assert_empty Proscenium::Manifest.manifest
  ensure
    Proscenium.config.manifest_path = orig if orig
  end

  # The manifest is assigned once at the end, so a load that fails to parse changes nothing.
  describe '.load! with a manifest that fails to parse' do
    it 'keeps the manifest it had' do
      dir = Pathname.new(Dir.mktmpdir('manifest'))
      path = dir.join('.manifest.json')
      path.write('{"outputs": ')
      orig = Proscenium.config.manifest_path
      Proscenium.config.manifest_path = path
      Proscenium::Manifest.manifest = { '/x.js' => ['/assets/x.js'] }

      assert_raises(JSON::ParserError) { Proscenium::Manifest.load! }
      assert_equal ['/assets/x.js'], Proscenium::Manifest['/x.js']
    ensure
      Proscenium.config.manifest_path = orig if orig
      FileUtils.rm_rf(dir) if dir
    end
  end

  # Boot loads the manifest before assets:precompile can replace it, so a manifest from the other
  # backend may only fail once a page needs it.
  describe 'a manifest loaded by a production Flyrail app' do
    def load_manifest(data)
      dir = Pathname.new(Dir.mktmpdir('manifest'))
      orig = Proscenium.config.manifest_path
      Proscenium.config.manifest_path = dir.join('.manifest.json')
      Proscenium.config.manifest_path.write(data.to_json)
      with_flyrail_production({}) do
        Proscenium::Manifest.load!
        yield
      end
    ensure
      Proscenium.config.manifest_path = orig if orig
      FileUtils.rm_rf(dir) if dir
    end

    let(:outputs) do
      { "#{Rails.root}/public/assets/x-1.js" => { entryPoint: "#{Rails.root}/app/x.js" } }
    end

    it 'loads one written by esbuild, and refuses its outputs when a page needs them' do
      load_manifest({ outputs: }) do
        found = Proscenium::Manifest['/app/x.js']
        assert_equal ['/assets/x-1.js'], found

        error = assert_raises(Proscenium::Error) do
          Proscenium::Manifest.page_outputs('/app/x.js', found)
        end
        assert_match(/written by esbuild.*assets:precompile/, error.message)
      end
    end

    # Earlier Flyrail builds recorded absolute paths, which may name another directory.
    it 'loads one written by an older Flyrail, and refuses its outputs when a page needs them' do
      group = { "#{Rails.root}/public/assets/styles/g.css" => { stylesheets: %w[a.css b.css] } }
      load_manifest({ flyrail: true, outputs: outputs.merge(group) }) do
        error = assert_raises(Proscenium::Error) do
          Proscenium::Manifest.page_outputs('/app/x.js', nil)
        end
        assert_match(/older Flyrail build.*assets:precompile/, error.message)
      end
    end

    it 'reads the logical paths of one written by Flyrail' do
      outputs = {
        'assets/modules/x-1.js' => { entryPoint: '/app/x.js',
                                     flyrailSheet: 'styles/x.css',
                                     modulepreload: ['modules/dep.js'] },
        'assets/modules/g-1.js' => { entryPoint: '/node_modules/@rubygems/gem1/index.js' },
        'assets/modules/p-1.js' => { entryPoint: '/node_modules/pkg/index.js' },
        'assets/styles/g.css' => { stylesheets: %w[a.css b.css] }
      }
      load_manifest({ flyrail: Proscenium::Manifest::FLYRAIL_FORMAT, outputs: }) do
        manifest = Proscenium::Manifest

        assert_equal ['/assets/modules/x-1.js'], manifest.page_outputs('/app/x.js', nil)
        assert_equal ['/assets/styles/x.css', ['/assets/modules/dep.js']],
                     manifest[[:flyrail, '/assets/modules/x-1.js']]
        assert_equal ['/assets/modules/g-1.js'], manifest['@rubygems/gem1/index.js']
        assert_equal ['/assets/modules/g-1.js'],
                     manifest.page_outputs('/node_modules/@rubygems/gem1/index.js', nil)
        assert_equal ['/assets/modules/p-1.js'], manifest['/node_modules/pkg/index.js']
        assert_equal [%w[/assets/styles/a.css /assets/styles/b.css], '/assets/styles/g.css'],
                     manifest[[:stylesheets, '/assets/styles/a.css']]
      end
    end
  end

  describe '.load! with a gem entry point' do
    around do |test|
      @dir = Pathname.new(Dir.mktmpdir('manifest'))
      path = @dir.join('.manifest.json')
      entry_point = Proscenium.root.join('lib/proscenium/runtime/bun.js').to_s
      out_path = "#{Rails.root}/public/assets/runtime/bun-$ABC123$.js"
      path.write({ outputs: { out_path => { entryPoint: entry_point } } }.to_json)
      orig = Proscenium.config.manifest_path
      Proscenium.config.manifest_path = path
      test.call
    ensure
      Proscenium.config.manifest_path = orig
      Proscenium::Manifest.reset!
      FileUtils.rm_rf(@dir) if @dir
    end

    it 'keys the entry point by its @rubygems path' do
      Proscenium::Manifest.load!

      assert_equal ['/assets/runtime/bun-$ABC123$.js'],
                   Proscenium::Manifest['@rubygems/proscenium/runtime/bun.js']
    end
  end
end
