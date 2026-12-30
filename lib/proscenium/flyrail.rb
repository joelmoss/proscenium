# frozen_string_literal: true

require 'openssl'
require_relative 'flyrail/compiler'

module Proscenium
  # Development backend. Workers share only the URL signing key, never a list of assets seen so
  # far. A dependency request can go to a different worker from its importer.
  module Flyrail
    autoload :Sheets, 'proscenium/flyrail/sheets'
    autoload :Publication, 'proscenium/flyrail/publication'
    LOCK = Mutex.new
    PREFIX = '/_flyrail/'

    module_function

    def module_url(path)
      "#{PREFIX}#{signature(path)}#{path}.mjs"
    end

    def verified_path(url)
      match = %r{\A/_flyrail/([0-9a-f]{64})(/.+)\.mjs\z}.match(url)
      return unless match && Rack::Utils.secure_compare(match[1], signature(match[2]))

      match[2]
    end

    def signature(path) = OpenSSL::HMAC.hexdigest('SHA256', key, path)

    def key
      @key ||= Rails.application.key_generator.generate_key('proscenium/flyrail/modules', 32)
                    .unpack1('H*')
    end

    def resolve(path)
      return [path, ''] if path.start_with?('https://', 'http://', '//')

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

    # `precompiled` is the value of `proscenium.env.PRECOMPILED`, so it is part of the snapshot.
    def compiler(precompiled: false)
      reason = Builder.refusal
      raise Compiler::Failure, reason if reason

      generation = Resolver.generation
      LOCK.synchronize do
        unless @compiler && @generation == generation && @precompiled == precompiled
          Compiler.load_library(Proscenium.config.flyrail_library) unless @compiler
          @compiler = Compiler.new(configuration(generation, precompiled:))
          @generation = generation
          @precompiled = precompiled
        end
        @compiler
      end
    end

    def configuration(generation, precompiled: false)
      project = Contexts::Map.project_root
      environment = Rails.env.to_s
      JSON.generate(root: Rails.root.to_s, project_root: project, gems: BundledGems.paths,
                    contexts: Contexts::Map.config(project, generation).fetch(:DependencyContexts),
                    environment:, conditions: [environment], env_vars:, precompiled:,
                    jsx_dev: Rails.env.development?,
                    relative_modules: Rails.env.production?,
                    source_maps: Rails.env.production? && Proscenium.config.flyrail_source_maps,
                    signing_key: Rails.env.production? ? nil : key,
                    aliases: Proscenium.config.aliases, external: Proscenium.config.external.to_a)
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
