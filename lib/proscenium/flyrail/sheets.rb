# frozen_string_literal: true

require 'base64'

module Proscenium
  module Flyrail
    module Sheets
      # Leave room for the signature and URL encoding under a 2 KiB request line.
      MAX_BYTES = 1350

      module_function

      def each_stylesheet(delete:, &)
        return published(delete:, &) if Rails.env.production?

        paths = []
        bytes = 0
        Importer.each_stylesheet(delete:) do |path, options|
          local = path.start_with?('/') && !path.start_with?('//') &&
                  path.end_with?('.css') && !path.match?(/[?#%]/) &&
                  !options[:css].is_a?(Hash)
          if !paths.empty? && (!local || bytes + path.bytesize > MAX_BYTES)
            yield url(paths), {}
            paths.clear
            bytes = 0
          end
          if local
            paths << path
            bytes += path.bytesize + 1
          else
            yield path, options
          end
        end
        yield url(paths), {} unless paths.empty?
      end

      def published(delete:)
        registrations = {}
        Importer.each_stylesheet(delete:) { |path, options| registrations[path] = options }
        paths = registrations.keys
        index = 0
        while index < paths.size
          path = paths[index]
          members, group = Manifest[[:stylesheets, path]]
          if members && paths[index, members.size] == members &&
             members.none? { registrations[it][:css].is_a?(Hash) }
            yield group, {}
            index += members.size
          else
            yield path, registrations[path]
            index += 1
          end
        end
      end

      # Collect only eager script roots. The stylesheet request still discovers imports on
      # demand, so rendering a Rails view never needs to walk the JavaScript graph.
      def companions(paths)
        bytes = 0
        groups = paths.slice_before do |path|
          split = bytes + path.bytesize > MAX_BYTES
          bytes = 0 if split
          bytes += path.bytesize + 1
          split
        end
        groups.map { url(it) }
      end

      def single(path)
        path.end_with?('.css') ? path : "#{Flyrail.module_url(path)}.css"
      end

      def url(paths)
        return single(paths.first) if paths.one?

        token = Base64.urlsafe_encode64(paths.join("\0"), padding: false)
        suffix = paths.first.end_with?('.css') ? '.css' : '.mjs.css'
        "#{PREFIX}#{Flyrail.signature(token)}/#{token}#{suffix}"
      end

      def verify(url)
        match = %r{\A/_flyrail/([0-9a-f]{64})/([\w-]+)(?:\.mjs)?\.css\z}.match(url)
        return unless match && Rack::Utils.secure_compare(match[1], Flyrail.signature(match[2]))

        Base64.urlsafe_decode64(match[2]).force_encoding(Encoding::UTF_8).split("\0")
      end

      # A group of mapped sheets is identified by its members in cascade order. When an
      # unmapped member or an @import fallback needs a body hash, use normal revalidation.
      def cached_tag(compiler, paths)
        revisions = paths.map do |path|
          tag, mapped = compiler.cached_tag(path, stylesheet: true)
          return nil unless mapped

          tag
        end
        [Digest::SHA256.hexdigest(revisions.join("\0")), true]
      end

      def build(paths, map:)
        sheets, revisions, maps = paths.map { Flyrail.build(it, stylesheet: true, map:) }.transpose
        # An external import after a style rule is ignored. Namespaces are scoped to a sheet.
        # Preserve those boundaries by asking the browser to load the originals in order.
        unless combinable?(sheets)
          return [paths.map { "@import #{JSON.generate(single(it))};" }.join("\n"), '', nil]
        end

        revision = Digest::SHA256.hexdigest(revisions.join("\0")) unless revisions.all?(&:empty?)
        [sheets.join("\n"), revision.to_s, map ? combine_maps(sheets, maps) : nil]
      end

      # An indexed v3 map keeps the individual sheets intact. Each starts on a fresh line,
      # including when its predecessor already ends with a newline.
      def combine_maps(sheets, maps)
        line = 0
        sections = []
        sheets.zip(maps) do |sheet, json|
          sections << { offset: { line:, column: 0 }, map: JSON.parse(json) } if json
          line += sheet.count("\n") + 1
        end
        JSON.generate(version: 3, sections:) unless sections.empty?
      end

      def combinable?(sheets)
        sheets.none? { it.match?(/@(?:import|namespace)\b/i) }
      end
    end
  end
end
