# frozen_string_literal: true

# Benchmark only. This worker serves one page. Learn the modules the browser actually requested
# rather than compiling a graph at render time. A cold worker or changed file gets a stable URL.
class VersionedModules
  def initialize(app)
    @app = app
    @seen = Concurrent::Map.new
  end

  def call(env)
    path = env['PATH_INFO']
    if env['QUERY_STRING'] == 'fragment' && Proscenium::Flyrail.verified_path(path)
      # Script src ignores import maps. A static import in a separate module follows the
      # current document's map, even if this request lands on another worker.
      return [200, { 'content-type' => 'text/javascript' }, ["import #{JSON.generate(path)}"]]
    end

    status, headers, body = response = @app.call(env)
    if path == '/catalog' && status == 200 && !env['HTTP_X_FRAGMENT'] && !env['HTTP_X_FRAGMENTS']
      return page(headers, body)
    end
    return response unless status == 200 && path.end_with?('.mjs') && headers['etag']

    entry = Proscenium::Flyrail.verified_path(path)
    return response unless entry

    @seen[path] = entry
    if env['QUERY_STRING'] == "v=#{headers['etag'].delete('"')}"
      headers['cache-control'] = 'private, max-age=31536000, immutable'
    end
    response
  end

  private

  def page(headers, body)
    html = +''
    body.each { |chunk| html << chunk }
    # A script src bypasses the import map. Leave the entry stable even on a back edge.
    compiler = Proscenium::Flyrail.compiler
    imports = {}
    @seen.each_pair do |url, path|
      next if html.include?(url)

      tag, = compiler.cached_tag(path, stylesheet: false)
      imports[url] = "#{url}?v=#{tag}" if tag
    end
    unless imports.empty?
      json = ERB::Util.json_escape(JSON.generate(imports:))
      html.sub!('<head>') { %(<head><script type="importmap">#{json}</script>) }
      headers.delete('etag')
      headers['content-length'] = html.bytesize.to_s
    end
    [200, headers, [html]]
  ensure
    body.close if body.respond_to?(:close)
  end
end
