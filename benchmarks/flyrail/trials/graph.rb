# frozen_string_literal: true

require_relative 'input_cache'
require_relative 'scanner'
require_relative 'versions'

module Flyrail
  # Trial only. Parse each changed file once. The captured dependencies are in first visit order:
  # a changed importer breaks validation before we try to open a target it has stopped using.
  class Graph < InputCache
    class Error < StandardError; end
    Document = Data.define(:bytes, :records, :definitions)

    def initialize(root, library, gems: Proscenium::BundledGems.paths, &publish)
      super(root, nil)
      @publish = publish
      @scanner = Scanner.new(library)
      @documents = {}
      @gems = gems
    end

    private

    def filename(key)
      return super unless key.start_with?('/@rubygems/')

      name, relative = key.delete_prefix('/@rubygems/').split('/', 2)
      root = @gems.fetch(name) { raise Error, "missing gem #{name}" }
      File.join(root, relative)
    end

    def read(key, seen)
      super
    rescue Errno::ENOENT, Errno::ENOTDIR
      raise Error, "missing stylesheet #{key}"
    end

    def document(path, seen)
      bytes = read(path, seen)
      previous = @documents[path]
      return previous if previous&.bytes.equal?(bytes)

      records = @scanner.scan(bytes)
      definitions = {}
      records.each { |record| definitions[record.name] = record if record.kind == :definition }
      @documents[path] = Document.new(bytes, records, definitions)
    rescue Scanner::Error => e
      raise Error, "#{path}: #{e.message}"
    end

    def discover(path, seen)
      linker = Linker.new(@publish) do |target, asset|
        asset ? read(target, seen) : document(target, seen)
      end
      source = linker.source(path)
      Entry.new(Versions.input(path, source, linker.definitions), linker.dependencies)
    end

    # The native compiler accepts one definition buffer per entry. Give each reachable
    # (file, name) its own short name in first-use order. Keep the calls for the compiler so a
    # nested mixin used repeatedly does not duplicate its body while Rails is generating links.
    class Linker
      attr_reader :dependencies, :definitions

      def initialize(publish, &load)
        @publish = publish
        @load = load
        @dependencies = {}
        @definitions = String.new(encoding: Encoding::BINARY)
        @names = {}
        @active = []
        @visits = 0
      end

      # Keep the fast path for a module without imports. Otherwise an ordered list of
      # (owner, CSS) pairs survives until the CSS request, including repeated imports.
      def source(path)
        tail = link(path)
        return tail unless @parts

        append(path, tail)
        @parts.freeze
      end

      private

      def link(path, name = nil)
        key = name ? "#{path}##{name}" : path
        raise Error, "cycle: #{(@active + [key]).join(' -> ')}" if @active.include?(key)
        return @names[key] if name && @names.key?(key)

        @visits += 1
        raise Error, "dependency limit at #{key}" if @active.size >= 32 || @visits > 4096

        doc = @load.call(path)
        @dependencies[path] = doc.bytes
        @active << key
        result = if name
                   definition = doc.definitions.fetch(name) { raise Error, "missing mixin #{key}" }
                   short = @names[key] = "m#{@names.size}"
                   body = render(path, doc, definition.body_start, definition.body_finish)
                   @definitions << "@define-mixin #{short} {" << body << "}\n"
                   short
                 else
                   render(path, doc, 0, doc.bytes.bytesize)
                 end
        @active.pop
        result
      end

      def append(path, text)
        return if text.empty?

        @size += text.bytesize
        raise Error, "expanded CSS limit at #{path}" if @size > 4 << 20

        @parts << [path, text.freeze].freeze
      end

      def render(path, doc, cursor, finish)
        return doc.bytes if doc.records.empty?

        output = String.new(encoding: Encoding::BINARY)
        doc.records.each do |record|
          next if record.start < cursor
          break if record.start >= finish

          output << doc.bytes.byteslice(cursor...record.start)
          case record.kind
          when :import
            @parts ||= []
            @size ||= 0
            append(path, output)
            target = resolve(path, record.url)
            append(target, link(target))
            output = String.new(encoding: Encoding::BINARY)
          when :asset
            output << asset_url(path, record.url)
          when :call
            target = record.url ? resolve(path, record.url) : path
            output << "@mixin #{link(target, record.name)};"
          end
          # Definitions are omitted here. Only a call can bring in a definition's contents.
          cursor = record.finish
          raise Error, "expanded CSS limit at #{path}" if output.bytesize > 4 << 20
        end
        output << doc.bytes.byteslice(cursor...finish)
      end

      # Resolve the path only. Query strings and SVG fragments belong to the asset, not the
      # file system. A URL in a mixin is relative to the definition, not its caller.
      def asset_url(owner, url)
        relative, separator, rest = url.partition(/[?#]/)
        return owner + url if relative.empty?

        resolved = File.absolute_path(relative, File.dirname(owner))
        if @publish
          # Keep the original file in the dependency set, even though CSS contains its digest.
          bytes = @dependencies[resolved] ||= @load.call(resolved, true)
          resolved = @publish.call(resolved, bytes)
        end
        resolved.gsub(/[\s"'()]/) { |char| format('%%%02X', char.ord) } + separator + rest
      end

      def resolve(importer, url)
        unless url.end_with?('.css') && !url.start_with?('//') && !url.match?(/[?#:]/)
          raise Error, "unsupported stylesheet #{url}"
        end

        url = "/#{url}" if url.start_with?('@rubygems/')
        path = File.expand_path(url, File.dirname(importer))
        return path if path.start_with?('/app/') || path.match?(%r{\A/@rubygems/[\w.-]+/.+})

        raise Error, "outside stylesheet roots: #{url}"
      end
    end
  end
end
