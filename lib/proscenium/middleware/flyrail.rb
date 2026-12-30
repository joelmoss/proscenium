# frozen_string_literal: true

module Proscenium
  class Middleware
    class Flyrail < Base
      def self.serve(request, path, type)
        if path.start_with?(Proscenium::Flyrail::PREFIX)
          entry = Proscenium::Flyrail.verified_path(path)
          return unless entry

          new(request).serve(entry, stylesheet: false)
        elsif type && !path.end_with?('.map') && type.new(request).renderable!
          new(request).serve(path, stylesheet: path.end_with?('.css'))
        end
      end

      def serve(entry, stylesheet:)
        body = Proscenium::Flyrail.build(entry, stylesheet:)
        etag = %("#{Digest::SHA256.hexdigest(body)}")
        render_response({ response: body, content_hash: etag }, source_map: false)
      end
    end
  end
end
