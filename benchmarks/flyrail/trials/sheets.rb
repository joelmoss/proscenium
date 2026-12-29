# frozen_string_literal: true

require_relative 'native'

module Flyrail
  # Only the roster's known CSS roots participate. Its dependency graph is fixed: one gem
  # definition for the shared session style, and one app definition for all twelve controls.
  # Proscenium still builds the JavaScript, including its import of session.module.css.
  class Sheets
    def initialize(app, library, sessions)
      @app = app
      @native = Concurrent::Delay.new { Native.new(library) }
      shared = Rails.root.join('app/shared.css')
      gem = Pathname(Proscenium::BundledGems.paths.fetch('gem1')).join('lib/colors.mixin.css')
      @sheets = sessions.to_h { |name| ["/app/roster/#{name}.module.css", shared] }
      @sheets['/app/roster/session.module.css'] = gem
      @cache = Concurrent::Map.new
    end

    def call(env)
      path = env['PATH_INFO']
      dependency = @sheets[path] or return @app.call(env)
      source = Rails.root.join(path.delete_prefix('/')).binread
      css, hit = fragment(path, source, dependency.binread)
      status = hit ? 'hit' : 'miss'
      [200, { 'content-type' => 'text/css', 'x-flyrail-cache' => status }, [css]]
    end

    private

    def suffix(path)
      file = path.delete_prefix('/')
      "_#{Proscenium::Utils.css_module_digest(Rails.root.join(file))}_" \
        "#{Proscenium::Utils.css_module_suffix(file)}"
    end

    def fragment(path, source, definitions)
      # Content validation counts in every request. No timestamps, invalidation hints or watcher.
      entry = @cache[path]
      hit = entry && entry[0] == source && entry[1] == definitions
      unless hit
        css = compile_sheet(path, source, definitions)
        entry = @cache[path] = [source, definitions, css]
      end
      [entry.last, hit]
    end

    def compile_sheet(path, source, definitions)
      native = @native.value!
      return native.compile(source, definitions, suffix(path)) unless source.is_a?(Array)

      output = String.new(encoding: Encoding::BINARY)
      source.each do |owner, text|
        scope = owner.end_with?('.module.css') ? suffix(owner) : ''
        output << native.compile(text, definitions, scope)
      end
      output
    end
  end
end
