# frozen_string_literal: true

module Flyrail
  # The edits move a whole directory, including the font, image and mixin. Only CSS imports and
  # React imports point to the new location. The moved files themselves do not need rewriting.
  class IdentityFixture
    def initialize(engine, font)
      @app = Rails.root.join('app/identity')
      @engine = engine.join('app/identity')
      @engine.mkpath
      FileUtils.cp(File.join(__dir__, 'identity.html.erb'), Rails.root.join('app/views/pages'))
      install('left', 'red', font)
      install('right', 'blue', font)
      @right = @app.join('right')
      @assets = {}
    end

    def advance(step)
      destination = [3, 4].include?(step) ? @engine : @app
      unless @right.parent == destination
        @right.rename(destination.join('right'))
        @right = destination.join('right')
      end
      color = step == 4 ? 'green' : 'blue'
      write(@right.join('Card.module.css'), card('right', color))
      write(@app.join('Shared.module.css'), ":root { --radius: #{step == 4 ? 11 : 7}px; }\n")
      cards = { left: @app.join('left/Card.module.css'), right: @right.join('Card.module.css') }
      imports = cards.transform_values { |path| "@import '#{specifier(path)}';\n" }
      first, second = step == 1 ? imports.values.reverse : imports.values
      second += first if step == 2
      write(@app.join('First.module.css'), first)
      write(@app.join('Second.module.css'), second)
      write(@app.join('index.jsx'), react(cards))
      @assets.clear
      cards.each_value do |card|
        %w[images/mark.svg fonts/glyph.ttf].each do |name|
          file = card.dirname.join(name)
          @assets[public_path("/#{file.relative_path_from(Rails.root)}")] = file
        end
      end
      cards
    end

    def public_path(path)
      prefix = "/#{@engine.relative_path_from(Rails.root)}/"
      path.sub(/\A#{Regexp.escape(prefix)}/, '/@rubygems/catalog/app/identity/')
    end

    def asset(path)
      file = @assets[path]
      return unless file

      type = file.extname == '.svg' ? 'image/svg+xml' : 'font/ttf'
      [200, { 'content-type' => type, 'cache-control' => 'no-cache' }, [file.binread]]
    end

    private

    def write(path, source)
      path.write(source) unless path.file? && path.read == source
    end

    def specifier(path)
      return "./#{path.relative_path_from(@app)}" if path.dirname.parent == @app

      public_path("/#{path.relative_path_from(Rails.root)}").delete_prefix('/')
    end

    def install(side, color, font)
      dir = @app.join(side)
      %w[images fonts mixins].each { |folder| dir.join(folder).mkpath }
      FileUtils.cp(font, dir.join('fonts/glyph.ttf'))
      dir.join('images/mark.svg').write(<<~SVG)
        <svg xmlns="http://www.w3.org/2000/svg" width="12" height="12">
          <circle id="icon" cx="6" cy="6" r="5" fill="#{color}"/>
        </svg>
      SVG
      dir.join('mixins/mark.css').write(<<~CSS)
        @define-mixin decorate {
          background-image: url('../images/mark.svg?side=#{side}#icon');
        }
      CSS
      dir.join('Card.module.css').write(card(side, color))
    end

    def card(side, color)
      <<~CSS
        @import '/app/identity/Shared.module.css';
        @font-face {
          font-family: Flyrail#{side.capitalize};
          src: url(./fonts/glyph.ttf?side=#{side}) format('truetype');
        }
        .card {
          color: #{color};
          border-radius: var(--radius);
          font-family: Flyrail#{side.capitalize};
          @mixin decorate from url('./mixins/mark.css');
        }
        :root { --winner: #{side}; }
      CSS
    end

    def react(cards)
      <<~JSX
        import { createRoot } from 'react-dom/client';
        import left from '#{specifier(cards.fetch(:left))}';
        import right from '#{specifier(cards.fetch(:right))}';
        createRoot(document.getElementById('root')).render(<>
          <button id="left" className={left.card}>&#xea60; Left</button>
          <button id="right" className={right.card}>&#xea60; Right</button>
        </>);
      JSX
    end
  end
end
