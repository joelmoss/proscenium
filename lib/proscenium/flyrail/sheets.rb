# frozen_string_literal: true

require 'base64'

module Proscenium
  module Flyrail
    module Sheets
      # Leave room for the signature and URL encoding under a 2 KiB request line.
      MAX_BYTES = 1350

      module_function

      def each_stylesheet(delete:)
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

      def url(paths)
        return paths.first if paths.one?

        token = Base64.urlsafe_encode64(paths.join("\0"), padding: false)
        "#{PREFIX}#{Flyrail.signature(token)}/#{token}.css"
      end

      def verify(url)
        match = %r{\A/_flyrail/([0-9a-f]{64})/([\w-]+)\.css\z}.match(url)
        return unless match && Rack::Utils.secure_compare(match[1], Flyrail.signature(match[2]))

        Base64.urlsafe_decode64(match[2]).force_encoding(Encoding::UTF_8).split("\0")
      end

      def build(paths)
        sheets = paths.map { Flyrail.build(it, stylesheet: true) }
        # An external import after a style rule is ignored. Namespaces are scoped to a sheet.
        # Preserve those boundaries by asking the browser to load the originals in order.
        if sheets.any? { it.match?(/@(?:import|namespace)\b/i) }
          return paths.map { "@import #{JSON.generate(it)};" }.join("\n")
        end

        sheets.join("\n")
      end
    end
  end
end
