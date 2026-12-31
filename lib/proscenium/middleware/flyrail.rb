# frozen_string_literal: true

module Proscenium
  class Middleware
    class Flyrail < Base
      Engine = Proscenium::Flyrail
      MAPS = "#{Engine::PREFIX}maps/".freeze

      def self.serve(request, path, type)
        if path.start_with?(MAPS)
          new(request).source_map(path)
        elsif path.start_with?(Engine::PREFIX)
          if path.end_with?('.mjs.css') &&
             (entry = Engine.verified_path(path.delete_suffix('.css')))
            kind = request.query_string == 'group' ? 'companion' : 'css'
            new(request).asset(entry, kind)
          elsif path.end_with?('.css')
            paths = Engine::Sheets.verify(path)
            new(request).asset(path, 'group', paths:) if paths
          elsif (entry = Engine.verified_path(path))
            if request.query_string == 'fragment' && Rails.env.development?
              code = "import #{JSON.generate(path)}"
              return [200, { 'content-type' => 'text/javascript' }, [code]]
            end

            kind = request.query_string == 'group' ? 'entry' : 'js'
            new(request).asset(entry, kind)
          end
        elsif type && !path.end_with?('.map') && type.new(request).renderable!
          # Only direct package requests may resolve a pnpm symlink to another identity.
          path = Engine.resolve(path).first if path.start_with?('/node_modules/')
          new(request).asset(path, path.end_with?('.css') ? 'css' : 'js')
        end
      end

      def asset(entry, kind, paths: nil)
        # Leave mixed date and ETag conditions to Action Dispatch's strict_freshness policy.
        if @request.if_none_match && !@request.if_modified_since && @request.if_none_match != '*'
          tag, mapped = cached_tag(entry, kind, paths)
          if tag && @request.etag_matches?(%("#{tag}"))
            headers = { 'etag' => %("#{tag}"), 'x-proscenium-middleware' => name }
            headers['sourcemap'] = map_url(tag, kind, entry) if mapped
            return [304, headers, []]
          end
        end

        body, revision = build(entry, kind, map: false, paths:)
        etag = revision.empty? ? Digest::SHA256.hexdigest(body) : revision
        result = render_response({ response: body, content_hash: %("#{etag}") }, source_map: false)
        result[1]['sourcemap'] = map_url(revision, kind, entry) unless revision.empty?
        if kind == 'js' && @request.path.start_with?(Engine::PREFIX) &&
           @request.query_string == "v=#{etag[0, 32]}"
          result[1]['cache-control'] = 'private, max-age=31536000, immutable'
        end
        result
      end

      def source_map(path)
        pattern = %r{\A([a-f0-9]{64})/(([a-f0-9]{64})/(js|css|group|entry|companion)(/.+))\.map\z}
        match = pattern.match(path.delete_prefix(MAPS))
        return unless match
        return unless Rack::Utils.secure_compare(match[1], Engine.signature("map\0#{match[2]}"))

        _, revision, json = build(match[5], match[4], map: true)
        return gone unless revision == match[3] && json

        etag = %("#{Digest::SHA256.hexdigest(json)}")
        render_response({ response: json, content_hash: etag }, source_map: false)
      rescue Builder::BuildError
        # The signed request names an earlier revision that no longer builds.
        gone
      end

      private

      def cached_tag(entry, kind, paths)
        compiler = Engine.compiler
        return Engine::Sheets.cached_tag(compiler, paths) if paths

        entry = "group:#{entry}" if %w[entry companion].include?(kind)
        compiler.cached_tag(entry, stylesheet: %w[css companion].include?(kind))
      rescue Engine::Compiler::Failure => e
        raise Builder::BuildError.new(entry, e.message)
      end

      def map_url(revision, kind, entry)
        target = "#{revision}/#{kind}#{entry}"
        signature = Engine.signature("map\0#{target}")
        "#{MAPS}#{signature}/#{Rack::Utils.escape_path(target)}.map"
      end

      def gone = [410, { 'cache-control' => 'no-store' }, []]

      def build(entry, kind, map:, paths: nil)
        if kind == 'group'
          Engine::Sheets.build(paths || Engine::Sheets.verify(entry), map:)
        elsif %w[entry companion].include?(kind)
          Engine.build("group:#{entry}", stylesheet: kind == 'companion', map:)
        else
          Engine.build(entry, stylesheet: kind == 'css', map:)
        end
      end
    end
  end
end
