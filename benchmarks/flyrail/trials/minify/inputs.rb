# frozen_string_literal: true

require 'bundler/setup'
require 'rails'
require 'action_controller/railtie'
require 'action_view/railtie'
require 'proscenium'
require 'tmpdir'
require_relative '../../application'
require_relative '../delivery'

module Flyrail
  # Benchmark only. Prints the rendered bodies, the resolved CSS and the class name suffixes that
  # every minifier starts from. Nothing here is minified, and no server is started.
  class MinifyInputs < Delivery
    COUNTER = '/app/counter/Counter.module.css'
    BODY = %r{<body>(.*)</body>}m
    LINKED = /data-flyrail="([^"]+)"/
    SOURCE_MAP = %r{/\*# sourceMappingURL=.*?\*/\s*}m

    def initialize(library)
      super(Application.instance, library, PagesController::SESSIONS, false)
      @sheets[COUNTER] = Rails.root.join('app/shared.css')
    end

    def to_h
      { suffixes:, pages: %w[board roster counter disclosure catalog].to_h { [it, page(it)] } }
    end

    private

    def suffixes
      Rails.root.glob('app/**/*.module.css').sort.to_h do |file|
        path = file.relative_path_from(Rails.root).to_s
        [path.delete_prefix('app/'), suffix(path)]
      end
    end

    def page(name)
      html = render(name)
      css = case name
            when 'board' then modules(linked(html) | Delivery.styles('/app/board/Details.jsx'))
            when 'roster' then modules(linked(html))
            when 'counter' then modules(Delivery.styles('/app/counter/index.jsx'))
            else bundle("app/#{name}/index.css")
            end
      { body: html[BODY, 1].strip, css: }
    end

    def render(name)
      env = Rack::MockRequest.env_for("/#{name}", 'HTTP_HOST' => 'localhost')
      status, _, body = call(env)
      html = +''
      body.each { html << it }
      body.close if body.respond_to?(:close)
      raise "#{name}: status #{status}" unless status == 200

      html.force_encoding(Encoding::UTF_8)
    end

    # The order that Rails registered the modules in, which is the order of the page's links.
    def linked(html)
      html.scan(LINKED).flat_map { |(paths)| paths.split }
    end

    def modules(paths)
      raise 'No CSS modules' if paths.empty?

      parts = []
      each_input(paths) { |*input| parts << compile_sheet(*input) }
      parts.join("\n").force_encoding(Encoding::UTF_8)
    end

    def bundle(path)
      Proscenium::Builder.build_to_string(path, Bundle: true)[:response].gsub(SOURCE_MAP, '')
    end
  end
end

library = File.expand_path(ARGV.fetch(0))
Dir.mktmpdir('flyrail') do |dir|
  Flyrail.prepare(Pathname(dir).realpath)
  Flyrail::PagesController.prepend(Flyrail::Delivery::Page)
  Proscenium::Utils.singleton_class.prepend(Flyrail::Delivery::Scope)
  puts Flyrail::MinifyInputs.new(library).to_h.to_json
end
