# frozen_string_literal: true

module Flyrail
  # Benchmark only. Keep the inputs of the last two HTML responses, not compiled CSS. Another
  # worker can serve a URL independently if it still has the same files and compiler.
  class Versions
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
      # v1 fixes the trial's path-to-class mapping and newline separator. Lengths separate
      # variable-size inputs even if a source contains a delimiter or a zero byte.
      digest = Digest::SHA256.new << 'flyrail-css-v1' << @compiler
      inputs.each do |path, source, definitions|
        digest << [path.bytesize, source.bytesize, definitions.bytesize].pack('Q>3')
        digest << path << source << definitions
      end
      digest.hexdigest
    end
  end
end
