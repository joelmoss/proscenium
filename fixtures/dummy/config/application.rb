# frozen_string_literal: true

require_relative 'boot'

require 'rails'
require 'active_record/railtie'
require 'active_model/railtie'
require 'action_controller/railtie'
require 'action_view/railtie'

# Require the gems listed in Gemfile, including any gems
# you've limited to :test, :development, or :production.
Bundler.require(*Rails.groups)
# require 'proscenium'

module Dummy
  class Application < Rails::Application
    config.load_defaults Rails::VERSION::STRING.to_f
    config.proscenium.flyrail_library = ENV.fetch('FLYRAIL_LIBRARY', nil)
    # React 18 ships a CommonJS runtime. The Bun fixture preloads it before the compiler plugin.
    if config.proscenium.flyrail_library && Rails.env.test?
      config.proscenium.external << 'react/jsx-runtime'
    end

    # Configuration for the application, engines, and railties goes here.
    #
    # These settings can be overridden in specific environments using the files
    # in config/environments, which are processed later.
    #
    # config.time_zone = "Central Time (US & Canada)"
    # config.eager_load_paths << Rails.root.join("extras")

    config.autoload_paths << "#{root}/app/views"
    config.autoload_paths << "#{root}/app/components"
    config.autoload_paths << "#{root}/app/views/layouts"
  end
end
