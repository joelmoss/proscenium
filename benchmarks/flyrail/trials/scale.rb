# frozen_string_literal: true

require_relative 'delivery'
require_relative 'grouping'
require_relative 'local_grouping'
require_relative 'versions'
require_relative 'input_cache'
require_relative 'graph'

module Flyrail
  # Synthetic Rails component pages, using the original control and card sources. Only the
  # fixture files and their import graph exist at boot. The first request still compiles CSS.
  class Scale < Delivery
    module Page
      def index
        delivery = request.env.fetch('flyrail.delivery')
        paths = delivery.paths(params.fetch(:section))
        @classes = paths.map do |path|
          helpers.css_module(:item, path: Rails.root.join(path.delete_prefix('/')))
        end
        registered = []
        Proscenium::Importer.each_stylesheet(delete: true) { |path, _| registered << path }
        started = Process.clock_gettime(Process::CLOCK_MONOTONIC)
        @links, snapshot = delivery.links(registered)
        elapsed = Process.clock_gettime(Process::CLOCK_MONOTONIC) - started
        response.set_header('Server-Timing', "links;dur=#{(elapsed * 1000).round(3)}")
        if snapshot
          response.set_header('X-Flyrail-Reads', snapshot.reads.to_s)
          response.set_header('X-Flyrail-Digests', snapshot.digests.to_s)
        end
        render 'pages/scale', layout: false
      end
    end

    def initialize(app, library, mode, count, layout)
      super(app, library, [], mode != 'separate')
      FileUtils.cp(File.join(__dir__, 'scale.html.erb'), Rails.root.join('app/views/pages'))
      @count = count
      @layout = layout
      mode, *options = mode.split('-')
      @graph_library = library if options.include?('graph')
      @modules = generate(count)
      @versions = Versions.new(library) if options.include?('versioned')
      if options.include?('cached')
        @input_cache = if @graph_library
                         Graph.new(Rails.root, library)
                       else
                         InputCache.new(Rails.root, @sheets)
                       end
      end
      @grouping = LocalGrouping.new if mode == 'local'
      @grouping = Grouping.new([paths('first'), paths('second')], @sheets) if mode == 'adaptive'
    end

    def links(paths)
      groups = runs(paths)
      return [groups.map(&:first), nil] unless @versions

      cache = @input_cache
      cache ||= Graph.new(Rails.root, @graph_library) if @graph_library
      snapshot = cache&.snapshot(paths)
      definitions = {} unless snapshot
      links = @versions.links(groups) do |members|
        snapshot ? snapshot.inputs.fetch_values(*members) : inputs(members, definitions)
      end
      [links, snapshot]
    end

    # Only the all-pages comparison asks for either list before a page is rendered.
    def paths(section)
      return @modules.first(@count) if section == 'first'

      fifth = @count / 5
      case @layout
      when 'shared'
        @modules.first(2 * fifth) + @modules.last(2 * fifth) + @modules[4 * fifth, fifth]
      when 'shifted'
        # Move A's last fifth into the middle of B. A fixed offset from page start cannot
        # reliably locate the same groups in both lists.
        @modules[@count, 2 * fifth] + @modules[4 * fifth, fifth] + @modules.last(2 * fifth)
      when 'interleaved'
        Array.new(@count) do |i|
          block, offset = i.divmod(5)
          offset < 3 ? @modules[i] : @modules[@count + (2 * block) + offset - 3]
        end
      end
    end

    private

    def groups(paths)
      @grouping ? @grouping.groups(paths) : super
    end

    def inputs(members, definitions = {})
      if @graph_library
        fresh = Graph.new(Rails.root, @graph_library).snapshot(members)
        return fresh.inputs.fetch_values(*members)
      end

      result = []
      each_input(members, definitions) do |path, source, defs|
        result << Versions.input(path, source, defs)
      end
      result
    end

    def versioned_css(members, env)
      version = env.fetch('QUERY_STRING').delete_prefix('v=')
      snapshot = @versions.lookup(version, members) { inputs(members) }
      return [409, { 'cache-control' => 'no-store' }, []] unless snapshot

      misses = 0
      parts = snapshot.map do |path, source, defs|
        output, hit = fragment(path, source, defs)
        misses += 1 unless hit
        output
      end
      body = parts.one? ? parts.first : parts.join("\n")
      headers = { 'content-type' => 'text/css',
                  'cache-control' => 'private, max-age=31536000, immutable',
                  'x-flyrail-work' => "#{misses},#{body.bytesize}" }
      [200, headers, [body]]
    end

    # Keep instrumentation small even with 500 misses. Chromium reports the wire status for
    # revalidations through CDP, whereas the normal response event exposes the cached 200.
    def css(members, env)
      return versioned_css(members, env) if @versions

      status, headers, body = super
      misses = headers.delete('x-flyrail-compiled').split.size
      headers['x-flyrail-work'] = "#{misses},#{body.first&.bytesize || 0}"
      [status, headers, body]
    end

    def generate(count)
      folder = Rails.root.join('app/roster')
      template = File.read(File.join(__dir__, '../slot.module.css')).sub('.slot', '.item')
      card = Rails.root.join('app/board/Card.module.css').read.gsub('.card', '.item')
      shared = Rails.root.join('app/shared.css')
      accent = Rails.root.join('app/accent.css')
      accent.write(shared.read.sub('7px', '9px'))
      fifth = count / 5
      extra = @layout == 'shifted' ? 4 * fifth : 2 * fifth
      Array.new(count + extra) do |i|
        name = "m#{i}.module.css"
        path = "/app/roster/#{name}"
        uses_accent = @layout == 'interleaved' ? (i % 5).zero? : i < fifth
        dependency = uses_accent ? accent : shared
        # Discovery gets only the allowlist of requestable roots, never the fixture's edges.
        @sheets[path] = @graph_library ? nil : dependency
        source = i.even? ? template.gsub('210', (i * 13 % 360).to_s) : card.dup
        # About one in sixteen modules has several additional variants, close to the sample's p95.
        5.times { |n| source << card.gsub('.item', ".variant_#{n}") } if (i % 16).zero?
        source.gsub!('../shared.css', "../#{dependency.basename}")
        folder.join(name).write(<<~CSS)
          #{source}
          .item { --module: #{i}; }
          :root { --winner: #{i}; }
        CSS
        path
      end
    end
  end
end
