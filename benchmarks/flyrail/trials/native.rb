# frozen_string_literal: true

require 'ffi'

module Flyrail
  # Benchmark ABI: three borrowed byte slices and one caller-owned destination. No native
  # allocation crosses this boundary. Each concurrent invocation owns its buffers.
  class Native
    SIGNATURE = (%i[pointer size_t] * 4).freeze
    ERRORS = { -1 => 'short buffer', -2 => 'malformed CSS', -3 => 'missing mixin',
               -4 => 'recursive mixin or depth limit' }.freeze

    def initialize(path)
      @library = FFI::DynamicLibrary.open(path, FFI::DynamicLibrary::RTLD_LOCAL |
                                              FFI::DynamicLibrary::RTLD_NOW)
      @entry = @library.find_function('flyrail_compile') or raise 'Missing compiler entry'
      @compile = FFI::Function.new(:int64, SIGNATURE, @entry, blocking: true)
      trap = @library.find_function('blood_last_trap_code')
      @trap = FFI::Function.new(:int32, [], trap) if trap
    end

    def buffers(source, definitions, suffix, capacity = nil)
      # Keep capacity independent of the implementation. A large expansion can exceed this
      # estimate, so the caller checks the status and retries with a bounded larger buffer.
      capacity ||= [1024, source.bytesize * 3].max
      # ffi passes String arguments to :pointer by address. Never mutate them during the call.
      [source.freeze, source.bytesize, definitions.freeze, definitions.bytesize,
       suffix.freeze, suffix.bytesize, FFI::MemoryPointer.new(:uint8, capacity, false), capacity]
    end

    def call(args)
      length = @compile.call(*args)
      raise 'Blood runtime trap' if length.zero? && @trap && !@trap.call.zero?
      raise 'Invalid output length' if length > args.last

      length
    end

    def compile(source, definitions, suffix)
      args = buffers(source, definitions, suffix)
      length = call(args)
      while length == -1 && args.last < 4 * 1024 * 1024
        args[-1] *= 2
        larger = FFI::MemoryPointer.new(:uint8, args.last, false)
        args[-2].free
        args[-2] = larger
        length = call(args)
      end
      raise ERRORS.fetch(length) if length.negative?

      args[-2].read_string_length(length)
    ensure
      args&.fetch(-2)&.free
    end

    def repeater(path)
      @driver = FFI::DynamicLibrary.open(path, FFI::DynamicLibrary::RTLD_NOW)
      repeat = FFI::Function.new(:int64, %i[pointer size_t] + SIGNATURE,
                                 @driver.find_function('flyrail_repeat'), blocking: true)
      ->(count, args) { repeat.call(@entry, count, *args) }
    end
  end
end
