# frozen_string_literal: true

module Flyrail
  class PagesController < ActionController::Base
    SESSIONS = %w[printing pottery weaving drawing carving painting photography lettering binding
                  textiles sculpture illustration].freeze

    def index
      @page = params.fetch(:page)
      @sessions = SESSIONS
      Proscenium::Importer.sideload(Rails.root.join('app', @page, 'index'), js: { type: 'module' })
      render 'pages/index', layout: false
    end
  end

  class Application < Rails::Application
    config.load_defaults 8.0
    config.eager_load = false
    config.enable_reloading = false
    config.secret_key_base = SecureRandom.hex(64)
    config.logger = Logger.new($stderr)
    config.log_level = :error
    config.proscenium.logging = false unless ARGV.first == 'published'
    config.public_file_server.enabled = true
  end

  def self.sources(root)
    FileUtils.cp_r(File.join(__dir__, 'app'), root)
    File.symlink(File.join(__dir__, 'node_modules'), root.join('node_modules'))
    template = File.read(File.join(__dir__, 'slot.module.css'))
    PagesController::SESSIONS.each_with_index do |session, i|
      root.join("app/roster/#{session}.module.css").write(template.gsub('210', (i * 30).to_s))
    end
    return unless %w[identity publish].include?(ARGV.first)

    require_relative 'trials/identity'
    Identity::Engine.config.root = root.join('engines/catalog').tap(&:mkpath)
    Proscenium::Utils.singleton_class.prepend(Identity::Scope, Delivery::Scope)
  end

  def self.prepare(root)
    if ARGV.first == 'published'
      require_relative 'trials/published'
      Published.install(root, Pathname(ARGV.fetch(1)))
    else
      sources(root)
    end
    Application.config.root = root
    Application.initialize!
    Application.routes.draw do
      get '/:page', to: 'flyrail/pages#index',
                    constraints: { page: /disclosure|catalog|counter|board|roster|identity/ }
    end
  end
end
