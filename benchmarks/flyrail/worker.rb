# frozen_string_literal: true

require 'bundler/setup'
require 'rails'
require 'action_controller/railtie'
require 'action_view/railtie'
require 'proscenium'
require 'puma'
require 'tmpdir'
require 'gem1' if ARGV.first == 'graph'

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
    config.proscenium.logging = false
    config.public_file_server.enabled = true
  end

  def self.prepare(root)
    FileUtils.cp_r(File.join(__dir__, 'app'), root)
    File.symlink(File.join(__dir__, 'node_modules'), root.join('node_modules'))
    template = File.read(File.join(__dir__, 'slot.module.css'))
    PagesController::SESSIONS.each_with_index do |session, i|
      root.join("app/roster/#{session}.module.css").write(template.gsub('210', (i * 30).to_s))
    end
    if ARGV.first == 'identity'
      require_relative 'trials/identity'
      Identity::Engine.config.root = root.join('engines/catalog').tap(&:mkpath)
    end
    Application.config.root = root
    Application.initialize!
    Application.routes.draw do
      get '/:page', to: 'flyrail/pages#index',
                    constraints: { page: /disclosure|catalog|counter|board|roster|identity/ }
    end
  end

  def self.publish(root)
    entries = Dir['app/*/index.{js,jsx,css}', 'app/roster/*.module.css', base: root]
    started = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    Proscenium::Builder.compile(Precompile: entries.map { "./#{it}" })
    elapsed = Process.clock_gettime(Process::CLOCK_MONOTONIC) - started
    Proscenium::Manifest.load!
    entries.each do |entry|
      outputs = Proscenium::Manifest["/#{entry}"] or raise "Missing manifest entry: #{entry}"
      outputs.each { raise "Missing output: #{it}" unless root.join("public#{it}").file? }
    end
    files = root.glob('public/assets/**/*.{js,css}')
    { ms: elapsed * 1000, entries: entries.size, outputs: files.size, bytes: files.sum(&:size) }
  end

  def self.native
    build = ->(path) { Proscenium::Builder.build_to_string(path)[:response] }
    cases = {
      'resolve React DOM' => -> { Proscenium::Builder.resolve('react-dom/client').last },
      'build CSS module' => -> { build.call('app/roster/session.module.css') },
      'build JSX board' => -> { build.call('app/board/index.jsx') }
    }
    cases.transform_values do |run|
      expected = run.call
      raise 'Empty builder result' if expected.empty?

      started = Process.clock_gettime(Process::CLOCK_MONOTONIC)
      result = run.call
      elapsed = Process.clock_gettime(Process::CLOCK_MONOTONIC) - started
      raise 'Changed result for unchanged input' unless result == expected

      { ms: elapsed * 1000 }
    end
  end

  def self.serve(root)
    prepare(root)
    pipe = IO.new(3, 'w')
    case ARGV.first
    when 'graph'
      require_relative 'trials/graph_trial'
      Proscenium::Utils.singleton_class.prepend(Delivery::Scope)
      pipe.puts({ graph: GraphTrial.run(ARGV.fetch(1)) }.to_json)
      return pipe.close
    when 'native'
      pipe.puts({ native: native }.to_json)
      return pipe.close
    end
    build = publish(root) if Rails.env.production?
    app = Application.instance
    case ARGV.first
    when 'trial'
      require_relative 'trials/sheets'
      app = Sheets.new(app, ARGV.fetch(1), PagesController::SESSIONS)
    when 'identity'
      PagesController.prepend(Identity::Page)
      Proscenium::Utils.singleton_class.prepend(Identity::Scope, Delivery::Scope)
      app = Identity.new(app, ARGV.fetch(1), ARGV.fetch(2) == 'combined', ARGV.fetch(3))
    when 'scale'
      require_relative 'trials/scale'
      PagesController.prepend(Scale::Page)
      Proscenium::Utils.singleton_class.prepend(Delivery::Scope)
      app = Scale.new(app, ARGV.fetch(1), ARGV.fetch(2), Integer(ARGV.fetch(3)), ARGV.fetch(4))
    when 'separate', 'combined'
      require_relative 'trials/delivery'
      PagesController.prepend(Delivery::Page)
      Proscenium::Utils.singleton_class.prepend(Delivery::Scope)
      # Equal specificity across files makes the browser expose any change to the order.
      root.glob('app/{roster,board}/*.module.css').each do |file|
        File.open(file, 'a') { it.puts "\n:root { --winner: #{file.basename('.module.css')}; }" }
      end
      app = Delivery.new(app, ARGV.fetch(1), PagesController::SESSIONS, ARGV.first == 'combined')
    end
    server = Puma::Server.new(app, nil, { min_threads: 1, max_threads: 6 })
    # The page-local trial replaces the worker while keeping Chromium's origin and HTTP cache.
    port = ARGV.first == 'scale' ? Integer(ARGV.fetch(5, 0)) : 0
    server.add_tcp_listener('127.0.0.1', port)
    server.run
    info = { port: server.connected_ports.fetch(0), root:, build:, rails: Rails.version,
             ruby: RUBY_DESCRIPTION, puma: Puma::Const::PUMA_VERSION }
    # The driver owns stdin. EOF shuts down the server even if the browser check fails.
    pipe.puts(info.to_json)
    pipe.close
    $stdin.read
  ensure
    server&.stop(true)
  end
end

Dir.mktmpdir('flyrail') { Flyrail.serve(Pathname(it).realpath) }
