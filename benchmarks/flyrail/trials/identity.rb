# frozen_string_literal: true

require_relative 'delivery'
require_relative 'graph'
require_relative 'identity_fixture'

module Flyrail
  # Benchmark only. The temporary engine is not installed in Bundler. Give the Rails helper the
  # same public name the graph and the JavaScript imports use, not the temporary checkout path.
  class Identity < Delivery
    class Engine < Rails::Engine
      engine_name 'catalog'
    end

    module Scope
      def css_module_relative_path(path)
        prefix = "#{Engine.root}/"
        return super unless path.to_s.start_with?(prefix)

        "@rubygems/catalog/#{path.to_s.delete_prefix(prefix)}"
      end
    end

    module Page
      def index
        delivery = request.env.fetch('flyrail.delivery')
        step = Integer(params.fetch(:step))
        @script = "/app/identity/index.jsx?step=#{step}"
        @classes = delivery.fixture.advance(step).transform_values do |path|
          helpers.css_module(:card, path:)
        end
        registered = []
        Proscenium::Importer.each_stylesheet(delete: true) { |path, _| registered << path }
        @links = delivery.links(registered)
        render 'pages/identity', layout: false
      end
    end

    ROOTS = %w[/app/identity/First.module.css /app/identity/Second.module.css].freeze
    attr_reader :fixture

    def initialize(app, library, combined, font, &)
      super(app, library, [], combined)
      @fixture = IdentityFixture.new(Engine.root, font)
      @library = library
      @gems = Proscenium::BundledGems.paths.merge('catalog' => Engine.root.to_s)
      @graph = graph(&)
      @versions = Versions.new(library)
      ROOTS.each { |path| @sheets[path] = nil }
    end

    def call(env)
      asset = @fixture.asset(env['PATH_INFO'])
      return asset if asset

      super
    end

    def links(registered)
      # Explicit CSS occurrences participate in the cascade. Rails and JS registrations of an
      # already covered file ask for its class names, not another copy at the end of the page.
      js = Delivery.styles('/app/identity/index.jsx')
      implicit = registered.map { @fixture.public_path(it) } | js
      snapshot = @graph.snapshot(ROOTS)
      covered = snapshot.inputs.values.flat_map { |_, parts| parts.map(&:first) }
      uncovered = implicit - covered
      raise "Uncovered modules: #{uncovered}" unless uncovered.empty?

      @versions.links(runs(ROOTS)) { |members| snapshot.inputs.fetch_values(*members) }
    end

    private

    def graph(&) = Graph.new(Rails.root, @library, gems: @gems, &)

    def css(members, env)
      version = env.fetch('QUERY_STRING').delete_prefix('v=')
      fresh = graph.snapshot(members).inputs.fetch_values(*members)
      snapshot = @versions.lookup(version, members) { fresh }
      raise 'Wrong stylesheet version' unless snapshot == fresh

      body = snapshot.map do |path, source, definitions|
        output, = fragment(path, source, definitions)
        output
      end.join("\n")
      control = fresh.map { |path, source, definitions| compile_sheet(path, source, definitions) }
      raise 'Stale compiled CSS' unless body == control.join("\n")

      [200, { 'content-type' => 'text/css', 'cache-control' => 'private, max-age=3600, immutable' },
       [body]]
    end
  end
end
