# frozen_string_literal: true

require_relative 'sheets'

module Flyrail
  # Benchmark only. The fixtures use explicit, same-directory imports and one default binding
  # per CSS Module. This is not a JavaScript parser or a general CSS concatenator.
  class Delivery < Sheets
    IMPORT = %r{^import (.+?) from ["']((?:\./|@rubygems/)[\w./-]+)["'];?}
    LAZY = %r{import\(["']\./([\w.]+)["']\)}
    SCRIPT = %r{\A/app/(board|roster|identity)/index\.jsx?\z}
    GROUP = %r{\A/app/(board|roster|identity)/([\w-]+(?:,[\w-]+)+)\.flyrail\.css\z}

    # This isolated worker uses one public identity for the Ruby helper, JS proxy and CSS.
    # The same URL must return the same class names under another installation directory.
    module Scope
      def css_module_digest(value)
        super(css_module_relative_path(value))
      end
    end

    # Gather the view's actual registrations before SideLoad turns them into individual tags.
    module Page
      def index
        super
        return unless %w[board roster].include?(@page)

        paths = Proscenium::Importer.imported.keys.flat_map do |path|
          if path.end_with?('.module.css')
            [path]
          else
            Delivery.styles(path)
          end
        end
        links = request.env.fetch('flyrail.delivery').runs(paths.uniq).map do |url, members|
          helpers.stylesheet_link_tag(url, extname: false, preload_links_header: false,
                                           data: { flyrail: members.join(' ') })
        end
        return unless response_body.first.gsub!(Proscenium::SideLoad::CSS_COMMENT, links.join)

        paths.each { Proscenium::Importer.imported.delete(it) }
      end
    end

    def self.import_path(folder, name)
      name.start_with?('@rubygems/') ? "/#{name}" : File.absolute_path(name, folder)
    end

    def self.styles(path, visited = Set.new)
      return [] unless visited.add?(path)
      return [path] if path.end_with?('.module.css')

      file = Rails.root.join(path.delete_prefix('/'))
      file.read.scan(IMPORT).flat_map do |_, name|
        styles(import_path(File.dirname(path), name), visited)
      end
    end

    def initialize(app, library, sessions, combined)
      super(app, library, sessions)
      @combined = combined
      Rails.root.glob('app/board/*.module.css').each do |file|
        @sheets["/app/board/#{file.basename}"] = Rails.root.join('app/shared.css')
      end
    end

    # Keep relative URLs in the same directory. Names and order travel in the URL, not in a
    # worker's cache. Only the benchmark's known modules can be requested.
    def runs(paths)
      groups(paths).map do |members|
        first = members.first
        next [first, members] if members.one?

        names = members.map { File.basename(it, '.module.css') }.join(',')
        ["#{File.dirname(first)}/#{names}.flyrail.css", members]
      end
    end

    def call(env)
      path = env['PATH_INFO']
      return javascript(path) if SCRIPT.match?(path)
      return css([path], env) if @sheets.key?(path)

      if (match = GROUP.match(path))
        members = match[2].split(',').map { "/app/#{match[1]}/#{it}.module.css" }
        return [404, {}, []] unless members.uniq == members && members.all? { @sheets.key?(it) }

        return css(members, env)
      end
      env['flyrail.delivery'] = self
      @app.call(env)
    end

    private

    def groups(paths)
      paths.chunk_while { |a, b| @combined && File.dirname(a) == File.dirname(b) }
    end

    def each_input(members, definitions = {})
      members.each do |path|
        file = @sheets.fetch(path)
        source = Rails.root.join(path.delete_prefix('/')).binread
        # A surviving import or namespace may not be moved behind another sheet's rules.
        raise "Unsupported sheet: #{path}" if source.match?(/@(?:import|namespace|charset)\b/i)

        defs = if source.include?('@mixin')
                 definitions[file] ||= file.binread
               else
                 ''
               end
        yield path, source, defs
      end
    end

    def css(members, env)
      misses = []
      parts = []
      each_input(members) do |path, source, defs|
        output, hit = fragment(path, source, defs)
        misses << path unless hit
        parts << output
      end
      body = parts.one? ? parts.first : parts.join("\n")
      etag = %("#{Digest::SHA256.hexdigest(body)}")
      headers = { 'content-type' => 'text/css', 'cache-control' => 'no-cache', 'etag' => etag,
                  'x-flyrail-compiled' => misses.join(' ') }
      return [304, headers, []] if env['HTTP_IF_NONE_MATCH'] == etag

      [200, headers, [body]]
    end

    # Adapt only the temporary JS sources on demand. Otherwise Proscenium also injects the CSS
    # into a style element, hiding a missing link and charging for a second compiler.
    def javascript(entry)
      [200, { 'content-type' => 'text/javascript' }, [compile_script(entry)]]
    end

    def compile_script(entry)
      Dir.mktmpdir('entry', Rails.root) { |dir| bundle_script(entry, dir) }
    end

    def bundle_script(entry, dir)
      FileUtils.cp(File.join(__dir__, 'loader.js'), dir)
      folder = File.dirname(entry)
      Rails.root.join(folder.delete_prefix('/')).glob('*.{js,jsx}').each do |file|
        source = adapt(file.read, folder)
        File.write(File.join(dir, file.basename), source)
      end
      path = File.join(File.basename(dir), File.basename(entry))
      Proscenium::Builder.build_to_string(path, Bundle: true, CodeSplitting: false)[:response]
    end

    def adapt(source, folder)
      source = source.gsub(IMPORT) do |line|
        name, file = Regexp.last_match.captures
        next line unless file.end_with?('.module.css')

        path = Delivery.import_path(folder, file)
        "import { classes as #{name}Classes } from './loader.js'; " \
          "const #{name} = #{name}Classes(#{suffix(path).to_json});"
      end
      return source unless source.match?(LAZY)

      code = source.gsub(LAZY) do |expression|
        target = File.join(folder, Regexp.last_match(1))
        modules = self.class.styles(target)
        "load(#{modules.to_json}, () => #{expression})"
      end
      "import { load } from './loader.js';\n#{code}"
    end
  end
end
