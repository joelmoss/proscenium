# frozen_string_literal: true

module Flyrail
  # Benchmark heuristic, not a size limit for the compiler. Never move a module to improve reuse.
  class Grouping
    TARGET = 32 * 1024

    def initialize(entries, dependencies)
      @dependencies = dependencies
      # A shared segment ends wherever its left or right neighbour changes across entry points.
      # Check both directions: a page may add a prefix, drop a suffix or insert a module.
      @before = {}
      @after = {}
      entries.each do |paths|
        paths.each_with_index do |path, i|
          remember(@before, path, i.positive? ? paths[i - 1] : nil)
          remember(@after, path, paths[i + 1])
        end
      end
    end

    def groups(paths)
      bytes = 0
      groups = []
      paths.each do |path|
        size = Rails.root.join(path.delete_prefix('/')).size
        previous = groups.last&.last
        unless previous && compatible?(previous, path, bytes, size)
          groups << []
          bytes = 0
        end
        groups.last << path
        bytes += size
      end
      groups
    end

    private

    def remember(index, path, neighbour)
      index[path] = index.fetch(path, neighbour) == neighbour ? neighbour : :varies
    end

    def compatible?(left, right, bytes, size)
      return false unless @after[left] == right && @before[right] == left
      return false if bytes + size > TARGET || File.dirname(left) != File.dirname(right)

      # Avoid splitting at every alternating dependency, but prefer a mixin boundary once
      # the group is half full. Otherwise editing one mixin can invalidate every response.
      bytes < TARGET / 2 || @dependencies.fetch(left) == @dependencies.fetch(right)
    end
  end
end
