# frozen_string_literal: true

module Flyrail
  # Benchmark only. The fixture supplies the edge from each module to its mixin. Check the
  # current entry's files, not every file ever requested by this worker.
  class InputCache
    FileState = Data.define(:stat, :bytes)
    Entry = Data.define(:input, :dependencies)
    Snapshot = Data.define(:inputs, :reads, :digests)

    def initialize(root, sheets)
      @filenames = Hash.new { |names, path| names[path] = File.join(root, path) }
      @sheets = sheets
      @files = {}
      @modules = {}
      @lock = Mutex.new
    end

    def snapshot(paths)
      @lock.synchronize do
        # A writer can replace an early input while we read a later one. Only publish a set
        # that survives the second pass. Never attach an old digest to newly read bytes.
        3.times do
          result = collect(paths)
          return result if result
        end
        raise 'Stylesheets changed throughout snapshot capture'
      end
    end

    private

    def collect(paths)
      seen = {}
      reads = 0
      changes = {}
      inputs = {}
      paths.each do |path|
        entry = @modules[path]
        unless entry&.dependencies&.all? { |key, bytes| read(key, seen).equal?(bytes) }
          entry = changes[path] = discover(path, seen)
        end
        inputs[path] = entry.input
      end
      seen.each do |key, state|
        return nil unless same_file?(state.stat, File.stat(filename(key)))

        reads += 1 unless state.equal?(@files[key])
      end
      @files.merge!(seen)
      @modules.merge!(changes) unless changes.empty?
      Snapshot.new(inputs, reads, changes.size)
    end

    def discover(path, seen)
      file = @sheets.fetch(path)
      source = read(path, seen)
      definitions = read(file, seen)
      raise "Unsupported sheet: #{path}" if source.match?(/@(?:import|namespace|charset)\b/i)

      Entry.new(Versions.input(path, source, definitions), { path => source, file => definitions })
    end

    def read(key, seen)
      return seen[key].bytes if seen.key?(key)

      file = filename(key)
      stat = File.stat(file)
      state = @files[key]
      unless state && same_file?(state.stat, stat)
        state = FileState.new(stat, File.binread(file).freeze)
      end
      seen[key] = state
      state.bytes
    end

    # Public module paths are strings. The trial's definition paths are absolute Pathnames.
    def filename(key)
      key.is_a?(String) ? @filenames[key] : key.to_path
    end

    def same_file?(before, after)
      before.ino == after.ino && before.dev == after.dev && before.size == after.size &&
        before.mtime == after.mtime && before.ctime == after.ctime
    end
  end
end
