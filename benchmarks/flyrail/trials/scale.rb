# frozen_string_literal: true

require_relative 'delivery'
require_relative 'grouping'

module Flyrail
  # Synthetic Rails component pages, using the original control and card sources. Only the
  # fixture files and their import graph exist at boot. The first request still compiles CSS.
  class Scale < Delivery
    module Page
      def index
        delivery = request.env.fetch('flyrail.delivery')
        paths = delivery.entries.fetch(params.fetch(:section))
        @classes = paths.map do |path|
          helpers.css_module(:item, path: Rails.root.join(path.delete_prefix('/')))
        end
        registered = []
        Proscenium::Importer.each_stylesheet(delete: true) { |path, _| registered << path }
        @links = delivery.runs(registered).map(&:first)
        render 'pages/scale', layout: false
      end
    end

    attr_reader :entries

    def initialize(app, library, mode, count)
      super(app, library, [], mode != 'separate')
      FileUtils.cp(File.join(__dir__, 'scale.html.erb'), Rails.root.join('app/views/pages'))
      @entries = generate(count)
      @grouping = Grouping.new(@entries.values, @sheets) if mode == 'adaptive'
    end

    private

    def groups(paths)
      @grouping ? @grouping.groups(paths) : super
    end

    # Keep instrumentation small even with 500 misses. Chromium reports the wire status for
    # revalidations through CDP, whereas the normal response event exposes the cached 200.
    def css(members, env)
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
      # Each page has a shared 40% prefix, its own 40% middle and a shared 20% suffix.
      fifth = count / 5
      paths = Array.new(count + (2 * fifth)) do |i|
        name = "m#{i}.module.css"
        path = "/app/roster/#{name}"
        dependency = i < fifth ? accent : shared
        @sheets[path] = dependency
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
      { 'first' => paths.first(count),
        'second' => paths.first(2 * fifth) + paths.last(2 * fifth) + paths[4 * fifth, fifth] }
    end
  end
end
