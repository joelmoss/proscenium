# frozen_string_literal: true

require_relative 'delivery'
require_relative 'graph'
require_relative 'graph_edits'

module Flyrail
  # Each edit gets a second build with no prior parse, source, version or fragment cache.
  # Independently check expected outputs in Chromium. Matching builds can share a compiler bug.
  class GraphTrial < Delivery
    def self.run(library)
      warm = new(library)
      results = []
      check = lambda do |label, entries, expected|
        cached = warm.build(entries)
        fresh = new(library).build(entries)
        unless cached.except(:compiled) == fresh.except(:compiled)
          raise "#{label}: incremental and fresh output differ"
        end

        if expected[:error]
          expected.fetch(:error).each do |part|
            raise "#{label}: expected #{part}, got #{cached}" unless cached[:error]&.include?(part)
          end
          results << { label:, error: cached[:error] }
        else
          raise "#{label}: #{cached[:error]}" if cached[:error]

          unless cached[:compiled] == expected.fetch(:compiled)
            raise "#{label}: expected #{expected[:compiled]}, compiled #{cached[:compiled]}"
          end

          results << { label:, css: cached.fetch(:css), styles: expected.fetch(:styles) }
        end
      end
      GraphEdits.run(Rails.root, &check)
      engines(&check)
      results
    end

    def self.engines
      # Reference an installed Rails engine, then a different bundled gem whose relative and
      # cross-gem mixins must all resolve from their own files. Only the app's copy is edited.
      root = Gem1::Engine.root
      green = Proscenium::BundledGems.virtual_path(root.join('lib/colors.mixin.css').to_s)
      raise 'Unexpected engine root' unless green == '@rubygems/gem1/lib/colors.mixin.css'

      entry = '/app/graph/engine.module.css'
      file = Rails.root.join(entry.delete_prefix('/'))
      imported = "@import '@rubygems/gem4/lib/gem4/styles.module.css';\n"
      styles = { 'h1' => { color: GraphEdits::RED }, 'h2' => { color: GraphEdits::BLUE },
                 'h3' => { color: GraphEdits::GREEN } }
      %w[green red].each do |name|
        file.write(imported + ":global(.probe) { @mixin #{name} from url('#{green}'); }")
        color = name == 'green' ? GraphEdits::GREEN : GraphEdits::RED
        expected = styles.merge('.probe' => { color: })
        yield "engine: #{name}", [entry], { compiled: [entry], styles: expected }
      end
      file.write(<<~CSS)
        /* @import 'ghost.css'; */ :global(.probe) { content: '@mixin fake;'; color: blue; }
      CSS
      expected = { '.probe' => { color: GraphEdits::BLUE } }
      yield 'engine: disconnect', [entry], { compiled: [entry], styles: expected }
    end

    def initialize(library)
      super(nil, library, [], true)
      @graph = Graph.new(Rails.root, library)
      @versions = Versions.new(library)
    end

    def build(entries)
      snapshot = @graph.snapshot(entries)
      links = @versions.links(runs(entries)) { |members| snapshot.inputs.fetch_values(*members) }
      compiled = []
      css = entries.map do |path|
        _, source, definitions = snapshot.inputs.fetch(path)
        output, hit = fragment(path, source, definitions)
        compiled << path unless hit
        output
      end
      { links:, compiled:, css: css.join("\n") }
    rescue Graph::Error => e
      { error: e.message }
    end
  end
end
