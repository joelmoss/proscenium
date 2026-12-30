# frozen_string_literal: true

module Proscenium
  class Middleware
    class Flyrail < Base
      def self.serve(request, path, type)
        if path.start_with?(Proscenium::Flyrail::PREFIX)
          if path.end_with?('.css')
            if path.end_with?('.mjs.css')
              entry = Proscenium::Flyrail.verified_path(path.delete_suffix('.css'))
              return new(request).serve(entry, stylesheet: true) if entry

              return
            end
            paths = Proscenium::Flyrail::Sheets.verify(path)
            return new(request).respond(Proscenium::Flyrail::Sheets.build(paths)) if paths

            return
          end

          entry = Proscenium::Flyrail.verified_path(path)
          return unless entry

          new(request).serve(entry, stylesheet: false)
        elsif type && !path.end_with?('.map') && type.new(request).renderable!
          # A public package path can be a pnpm symlink. Only direct requests may resolve
          # to another identity. Signed imports above must still match their original target.
          path = Proscenium::Flyrail.resolve(path).first if path.start_with?('/node_modules/')
          new(request).serve(path, stylesheet: path.end_with?('.css'))
        end
      end

      def serve(entry, stylesheet:)
        respond(Proscenium::Flyrail.build(entry, stylesheet:))
      end

      def respond(body)
        etag = %("#{Digest::SHA256.hexdigest(body)}")
        render_response({ response: body, content_hash: etag }, source_map: false)
      end
    end
  end
end
