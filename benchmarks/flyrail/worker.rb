# frozen_string_literal: true

require 'bundler/setup'
require 'rails'
require 'action_controller/railtie'
require 'action_view/railtie'
require 'proscenium' unless ARGV.first == 'published'
require 'puma'
require 'tmpdir'
require 'gem1' if ARGV.first == 'graph'
require_relative 'application'

module Flyrail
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
    when 'publish'
      require_relative 'trials/publication'
      publication = Publication.new(ARGV.fetch(1), ARGV.fetch(2), Pathname(ARGV.fetch(3)))
      publication.write(JSON.parse(ARGV.fetch(4)))
      pipe.puts({ source: root }.to_json)
      return pipe.close
    end
    build = publish(root) if ARGV.first == 'production'
    app = Application.instance
    case ARGV.first
    when 'trial'
      require_relative 'trials/sheets'
      app = Sheets.new(app, ARGV.fetch(1), PagesController::SESSIONS)
    when 'identity'
      PagesController.prepend(Identity::Page)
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
