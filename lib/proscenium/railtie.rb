# frozen_string_literal: true

require 'rails'

ENV['RAILS_ENV'] = Rails.env

module Proscenium
  class Railtie < ::Rails::Engine
    isolate_namespace Proscenium

    config.proscenium = ActiveSupport::OrderedOptions.new
    config.proscenium.debug = false
    # Source maps written by assets:precompile with esbuild: 'linked', 'external' (no comment in the
    # asset naming its map) or 'none'.
    config.proscenium.esbuild_source_maps = 'linked'
    config.proscenium.compiler = :esbuild
    config.proscenium.flyrail_source_maps = false
    config.proscenium.flyrail_group_entries = false
    config.proscenium.flyrail_versioned_modules = true
    config.proscenium.logging = true
    config.proscenium.bundle = true
    config.proscenium.side_load = true
    config.proscenium.code_splitting = true
    config.proscenium.ensure_loaded = :raise
    config.proscenium.aliases = {}
    config.proscenium.external = Set['*.rjs', '*.gif', '*.jpg', '*.png', '*.woff2', '*.woff']
    config.proscenium.precompile = Set.new
    config.proscenium.output_dir = '/assets'

    # List of environment variable names that should be passed to the builder, which will then be
    # passed to esbuild's `Define` option. Being explicit about which environment variables are
    # defined means a faster build, as esbuild will have less to do.
    config.proscenium.env_vars = Set.new

    config.action_dispatch.rescue_templates = {
      'Proscenium::Builder::BuildError' => 'build_error'
    }

    config.after_initialize do |app|
      if config.proscenium.key?(:flyrail_library)
        raise ArgumentError, 'Replace flyrail_library with config.proscenium.compiler = :flyrail'
      end
      unless %i[esbuild flyrail].include?(config.proscenium.compiler)
        raise ArgumentError, 'Set config.proscenium.compiler to :esbuild or :flyrail'
      end

      Proscenium::Flyrail::Settings.validate!(config.proscenium) if Proscenium.flyrail?
      config.proscenium.output_path ||=
        Pathname.new(File.join(app.config.paths['public'].first, app.config.proscenium.output_dir))
      config.proscenium.manifest_path = config.proscenium.output_path.join('.manifest.json')

      Proscenium::Manifest.load! if !Proscenium.flyrail? || Rails.env.production?

      project = Proscenium::Contexts::Map.project_root
      if (notice = Proscenium::Contexts::Map.adoption_notice(project))
        Rails.logger.info "[Proscenium] #{notice}"
      end
      # Production finds stale contexts at assets:precompile, which refuses to compile. Elsewhere
      # the first mapping generation starts here, so a change after boot, such as running
      # `proscenium install`, starts the next one. No Go call: Puma may fork after boot.
      unless Rails.env.production?
        generation, = Proscenium::Contexts::MappingGeneration.refresh(project)
        if (stale = Proscenium::Contexts::Stale.message(project, generation))
          Rails.logger.warn "[Proscenium] #{stale}"
        end
      end

      if config.proscenium.logging
        require 'proscenium/log_subscriber'
        Proscenium::LogSubscriber.attach_to :proscenium
      end

      ActiveSupport.on_load(:action_view) do
        include Proscenium::Helper
      end
    end

    initializer 'proscenium.debugging' do
      tpl_path = root.join('lib', 'proscenium', 'templates').to_s
      ActionDispatch::DebugView::RESCUES_TEMPLATE_PATHS << tpl_path
    end

    initializer 'proscenium.middleware' do |app|
      unless config.proscenium.logging
        app.middleware.insert_before Rails::Rack::Logger, Proscenium::Middleware::SilenceRequest
      end

      app.middleware.insert_after Rack::Sendfile, Proscenium::Middleware::Vendor
      app.middleware.insert_after Rack::Sendfile, Proscenium::Middleware::Chunks

      # Ensure the middleware is inserted as early as possible.
      if app.config.consider_all_requests_local
        app.middleware.insert_before ActionDispatch::ActionableExceptions, Proscenium::Middleware
      elsif app.config.reloading_enabled?
        app.middleware.insert_before ActionDispatch::Reloader, Proscenium::Middleware
      else
        app.middleware.insert_before ActionDispatch::Callbacks, Proscenium::Middleware
      end
    end

    initializer 'proscenium.sideloading' do
      ActiveSupport.on_load(:action_controller) do
        ActionController::Base.include EnsureLoaded
        ActionController::Base.include SideLoad::Controller
      end
    end

    initializer 'proscenium.monkey_patches' do
      ActiveSupport.on_load(:action_view) do
        ActionView::Base.prepend Monkey::Base
        ActionView::TemplateRenderer.prepend Monkey::TemplateRenderer
        ActionView::PartialRenderer.prepend Monkey::PartialRenderer
        ActionView::CollectionRenderer.prepend Monkey::CollectionRenderer
      end
    end

    rake_tasks do
      load 'proscenium/railties/assets.rake'
    end
  end
end
