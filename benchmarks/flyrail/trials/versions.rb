# frozen_string_literal: true

module Flyrail
  # Benchmark only. Keep the inputs of the last two HTML responses, not compiled CSS. Another
  # worker can serve a URL independently if it still has the same files and compiler.
  class Versions
    # Both policies use the same fixed-width module digests. Retain the exact inputs alongside
    # the digest so an edit cannot change what a request for an earlier version compiles.
    def self.input(path, source, definitions)
      digest = Digest::SHA256.new
      if source.is_a?(Array)
        # The same bytes in another module produce different scoped selectors.
        digest << 'parts' << [source.size].pack('Q>')
        source.each do |owner, text|
          digest << [owner.bytesize, text.bytesize].pack('Q>2') << owner << text
        end
        digest << definitions
      else
        digest << [path.bytesize, source.bytesize, definitions.bytesize].pack('Q>3')
        digest << path << source << definitions
      end
      [path, source, definitions, digest.digest].freeze
    end

    def initialize(library)
      @compiler = Digest::SHA256.file(library).digest
      @recent = []
      @lock = Mutex.new
    end

    def links(runs)
      page = {}
      links = runs.map do |url, members|
        inputs = yield members
        version = fingerprint(inputs)
        page[version] = [members, inputs]
        "#{url}?v=#{version}"
      end
      @lock.synchronize do
        @recent.shift if @recent.size == 2
        @recent << page
      end
      links
    end

    def lookup(version, members)
      @lock.synchronize do
        @recent.reverse_each do |page|
          entry = page[version]
          return entry.last if entry && entry.first == members
        end
      end
      inputs = yield
      inputs if fingerprint(inputs) == version
    end

    private

    def fingerprint(inputs)
      # v2 changes the digest format, not the path-to-class mapping or newline separator.
      digest = Digest::SHA256.new << 'flyrail-css-v2' << @compiler
      inputs.each { |input| digest << input.last }
      digest.hexdigest
    end
  end
end
