# frozen_string_literal: true

require 'base64'
require 'openssl'

module Proscenium
  # Development backend. Workers share only the URL signing key, never a list of assets seen so
  # far. A dependency request can go to a different worker from its importer.
  module Flyrail
    autoload :Compiler, 'proscenium/flyrail/compiler'
    autoload :Sheets, 'proscenium/flyrail/sheets'
    autoload :Settings, 'proscenium/flyrail/settings'
    autoload :Publication, 'proscenium/flyrail/publication'
    LOCK = Mutex.new
    PREFIX = '/_flyrail/'

    module_function

    def module_url(path)
      "#{PREFIX}#{module_signature(path)}#{path}.mjs"
    end

    def verified_path(url)
      match = %r{\A/_flyrail/([\w-]{43})(/.+)\.mjs\z}.match(url)
      return unless match && Rack::Utils.secure_compare(match[1], module_signature(match[2]))

      match[2]
    end

    # Each module signature appears twice in the import map. Keep all 256 bits in 43 URL characters.
    def module_signature(path)
      Base64.urlsafe_encode64(OpenSSL::HMAC.digest('SHA256', key, path), padding: false)
    end

    def signature(path) = OpenSSL::HMAC.hexdigest('SHA256', key, path)

    def key
      @key ||= Rails.application.key_generator.generate_key('proscenium/flyrail/modules', 32)
                    .unpack1('H*')
    end

    def resolve(path)
      return [path, ''] if path.start_with?('https://', 'http://', '//')

      # Rails callers also pass app-relative filenames without a leading slash.
      path = "/#{path}" if !path.start_with?('/') && Rails.root.join(path).file?
      compiler.resolve(path)
    rescue Compiler::Failure => e
      raise Builder::ResolveError.new(path, e.message)
    end

    def build(path, stylesheet:, map: false)
      identifier = path.delete_prefix('/')
      ActiveSupport::Notifications.instrument('build.proscenium', identifier:) do
        compiler.asset(path, stylesheet:, map:)
      end
    rescue Compiler::Failure => e
      raise Builder::BuildError.new(path, e.message)
    end

    # Compiles a module for a JavaScript test runner. `external` names the modules that the runner
    # provides itself. Returns the code, and the file behind each import, or nil when it has none.
    def test_module(path, map:, external:)
      identifier = path.delete_prefix('/')
      ActiveSupport::Notifications.instrument('build.proscenium', identifier:) do
        compiler(external:).test_module(path, map:).values_at('code', 'imports')
      end
    rescue Compiler::Failure => e
      raise Builder::BuildError.new(path, e.message)
    end

    # `precompiled` is the value of `proscenium.env.PRECOMPILED`, so it is part of the snapshot.
    # `external` is added to the app's own. Each combination keeps its own snapshot, so a test
    # runner can alternate between them.
    def compiler(precompiled: false, external: [])
      reason = Builder.refusal
      raise Compiler::Failure, reason if reason

      generation = Resolver.generation
      LOCK.synchronize do
        @compilers ||= {}
        unless @generation == generation
          @compilers.clear
          @generation = generation
        end
        @compilers[[Rails.env, precompiled, external]] ||=
          Compiler.new(configuration(generation, precompiled:, external:))
      end
    end

    def configuration(generation, precompiled: false, external: [])
      project = Contexts::Map.project_root
      environment = Rails.env.to_s
      published = Rails.env.production? && external.empty?
      source_maps = Rails.env.development? || (published && Proscenium.config.flyrail_source_maps)
      JSON.generate(root: Rails.root.to_s, project_root: project, gems: BundledGems.paths,
                    contexts: Contexts::Map.config(project, generation).fetch(:DependencyContexts),
                    environment:, conditions: [environment], env_vars:, precompiled:,
                    jsx_dev: Rails.env.development?,
                    relative_modules: published,
                    source_maps:,
                    signing_key: published ? nil : key,
                    aliases: Proscenium.config.aliases,
                    external: Proscenium.config.external.to_a + external)
    end

    # The app's declared variables that are set. The compiler defines the built-in names itself,
    # from `environment` and `precompiled`. Under LANG=C, Ruby tags a non-ASCII value as binary,
    # which JSON cannot encode.
    def env_vars
      ENV.slice(*Proscenium.env_var_names)
         .except(*DEFAULT_ENV_VARS, 'PRECOMPILED')
         .transform_values { it.dup.force_encoding(Encoding::UTF_8) }
    end
  end
end
