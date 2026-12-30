# frozen_string_literal: true

require 'ffi'
require 'json'

module Flyrail
  # Trial only. Pass an application-selected logical path, not an HTTP request path.
  class Compiler
    extend FFI::Library

    class Output < FFI::Struct
      layout :data, :pointer, :length, :size_t, :failed, :bool
    end

    directory = File.expand_path('../../../../tmp/flyrail-js/release', __dir__)
    ffi_lib File.join(directory, FFI.map_library_name('flyrail_js'))
    attach_function :flyrail_open, [:string, Output.by_ref], :pointer, blocking: true
    attach_function :flyrail_close, [:pointer], :void
    attach_function :flyrail_module, %i[pointer string], Output.by_value, blocking: true
    attach_function :flyrail_group, %i[pointer string], Output.by_value, blocking: true
    attach_function :flyrail_free, [Output.by_value], :void

    # Open a new snapshot when dependencies or Rails configuration change.
    def initialize(config)
      error = Output.new
      pointer = flyrail_open(config, error)
      consume(error) if pointer.null?
      @snapshot = FFI::AutoPointer.new(pointer, self.class.method(:flyrail_close))
    end

    def compile(entry)
      consume(flyrail_module(@snapshot, entry))
    end

    def group(*entries)
      JSON.parse(consume(flyrail_group(@snapshot, JSON.generate(entries))))
    end

    private

    def consume(output)
      text = output[:data].read_string_length(output[:length]).force_encoding(Encoding::UTF_8)
      raise text if output[:failed]

      text
    ensure
      flyrail_free(output) if output
    end
  end
end
