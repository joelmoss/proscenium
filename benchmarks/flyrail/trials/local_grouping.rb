# frozen_string_literal: true

require 'digest/sha2'

module Flyrail
  # Benchmark only. Each full window nominates its lowest ranked public path as a boundary.
  # Windows entirely within a shared run nominate the same paths, regardless of what preceded
  # them. No file sizes, process-specific hashes, previous requests or other entries are inputs.
  class LocalGrouping
    WINDOW = 32

    def groups(paths)
      paths.chunk_while { |a, b| File.dirname(a) == File.dirname(b) }.flat_map do |run|
        partition(run)
      end
    end

    private

    def partition(run)
      return [run] if run.size <= WINDOW

      groups = []
      start = 0
      candidates = []
      run.each_with_index do |path, i|
        # Keep only potential minima, in increasing rank order. The oldest wins a tie.
        rank = Digest::SHA256.digest(path).unpack1('Q>')
        candidates.shift if candidates.first && candidates.first[0] <= i - WINDOW
        candidates.pop while candidates.last && candidates.last[1] > rank
        candidates << [i, rank]
        next if i + 1 < WINDOW

        boundary = candidates.first[0]
        next if boundary == start

        groups << run[start...boundary]
        start = boundary
      end
      groups << run[start..]
    end
  end
end
