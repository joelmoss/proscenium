# frozen_string_literal: true

require 'ffi'

module Flyrail
  # Benchmark only. Lists the imports, mixin calls, root mixin definitions and relative asset URLs
  # in a stylesheet. Offsets are in bytes, so slice the source with `byteslice`. Resolving is up to
  # the caller. An asset starts and finishes at its URL, inside any quotes. Those in a definition's
  # body come after the definition.
  class Scanner
    class Error < StandardError; end
    Record = Data.define(:kind, :start, :finish, :name, :url, :body_start, :body_finish)

    KINDS = %i[import call definition asset].freeze
    ERRORS = { -2 => 'malformed CSS', -5 => 'unsupported directive or URL' }.freeze
    FIELDS = 9
    CAPACITY = 64

    def initialize(path)
      @library = FFI::DynamicLibrary.open(path, FFI::DynamicLibrary::RTLD_LOCAL |
                                              FFI::DynamicLibrary::RTLD_NOW)
      entry = @library.find_function('flyrail_scan') or raise 'Missing scanner entry'
      # Not a blocking call: holding the GVL stops another thread changing the source.
      @scan = FFI::Function.new(:int64, %i[pointer size_t pointer size_t], entry)
    end

    def scan(source)
      count, fields = read(source, CAPACITY)
      # The first pass returns the full count, so a second always has room.
      _, fields = read(source, count) if count > CAPACITY
      fields.each_slice(FIELDS).map { record(source, *it) }
    end

    private

    def read(source, capacity)
      output = FFI::MemoryPointer.new(:int64, capacity * FIELDS, false)
      count = @scan.call(source, source.bytesize, output, capacity)
      raise Error, ERRORS.fetch(count) if count.negative?

      [count, output.read_array_of_int64([count, capacity].min * FIELDS)]
    ensure
      output&.free
    end

    def record(source, kind, start, finish, *ranges)
      name, url, body = ranges.each_slice(2).map { |from, to| [from, to] unless from.negative? }
      Record.new(KINDS.fetch(kind), start, finish, text(source, name), text(source, url),
                 *(body || [nil, nil]))
    end

    def text(source, range)
      source.byteslice(range[0]...range[1]) if range
    end
  end
end
