# frozen_string_literal: true

require 'ffi'
require 'json'
require_relative '../error'

module Proscenium
  module Flyrail
    # Each compiler owns a snapshot. Keep it alive across calls, including when another thread
    # replaces the current snapshot after a package install.
    class Compiler
      extend FFI::Library

      class Failure < Proscenium::Error; end

      class Output < FFI::Struct
        layout :data, :pointer, :length, :size_t, :failed, :bool
      end

      # Autoloaded on first use, after Rails has booted. Only load this gem's own binary.
      LIBRARY_PATH = File.expand_path("../ext/#{FFI.map_library_name('flyrail_js')}", __dir__)
      unless File.file?(LIBRARY_PATH)
        require_relative '../builder'
        raise Builder::UnsupportedPlatform, LIBRARY_PATH
      end

      ffi_lib LIBRARY_PATH
      attach_function :flyrail_open, [:string, Output.by_ref], :pointer, blocking: true
      attach_function :flyrail_close, [:pointer], :void
      attach_function :flyrail_module, %i[pointer string], Output.by_value, blocking: true
      attach_function :flyrail_test_module, %i[pointer string bool], Output.by_value, blocking: true
      attach_function :flyrail_asset, %i[pointer string bool pointer pointer], Output.by_value,
                      blocking: true
      attach_function :flyrail_cached_tag, %i[pointer string bool pointer], :uint8, blocking: true
      attach_function :flyrail_import_map, %i[pointer string], Output.by_value, blocking: true
      attach_function :flyrail_stylesheet, %i[pointer string], Output.by_value, blocking: true
      attach_function :flyrail_resolve, %i[pointer string], Output.by_value, blocking: true
      attach_function :flyrail_group, %i[pointer string], Output.by_value, blocking: true
      attach_function :flyrail_check, %i[pointer string], Output.by_value, blocking: true
      attach_function :flyrail_free, [Output.by_value], :void

      def initialize(config)
        error = Output.new
        pointer = flyrail_open(config, error)
        consume(error) if pointer.null?
        @snapshot = FFI::AutoPointer.new(pointer, self.class.method(:flyrail_close))
      end

      def compile(entry) = consume(flyrail_module(@snapshot, entry))
      def import_map(roots) = consume(flyrail_import_map(@snapshot, JSON.generate(roots)))
      def stylesheet(entry) = consume(flyrail_stylesheet(@snapshot, entry))
      def resolve(entry) = JSON.parse(consume(flyrail_resolve(@snapshot, entry)))

      def test_module(entry, map:)
        JSON.parse(consume(flyrail_test_module(@snapshot, entry, map)))
      end

      def cached_tag(entry, stylesheet:)
        digest = FFI::MemoryPointer.new(:char, 64, false)
        status = flyrail_cached_tag(@snapshot, entry, stylesheet, digest)
        [digest.read_string_length(64), status == 2] unless status.zero?
      end

      def asset(entry, stylesheet:, map:)
        revision = FFI::MemoryPointer.new(:char, 65)
        slot = Output.new if map
        code = consume(flyrail_asset(@snapshot, entry, stylesheet, revision, slot&.pointer))
        json = consume(slot) if slot
        [code, revision.read_string, json == '' ? nil : json]
      end

      def check(entries)
        JSON.parse(consume(flyrail_check(@snapshot, JSON.generate(entries))))
      end

      def group(*entries)
        JSON.parse(consume(flyrail_group(@snapshot, JSON.generate(entries))))
      end

      private

      def consume(output)
        text = output[:data].read_string_length(output[:length]).force_encoding(Encoding::UTF_8)
        raise Failure, text if output[:failed]

        text
      ensure
        flyrail_free(output) if output
      end
    end
  end
end
