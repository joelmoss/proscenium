# frozen_string_literal: true

require 'bundler/setup'
require 'digest'
require 'json'
require 'open3'
require_relative 'native'

module Flyrail
  class Measure
    ROOT = File.expand_path('..', __dir__)
    SUFFIX = '_1a2b3c4d_app-board-card-module'
    DEFS = File.binread("#{ROOT}/app/shared.css").freeze
    SMALL = File.binread("#{ROOT}/slot.module.css").freeze
    CARD = File.binread("#{ROOT}/app/board/Card.module.css").freeze
    # Same classes, separate rules. Includes nested selectors, layers and shared mixin calls.
    LARGE = (CARD * 6).freeze

    def initialize(library, driver)
      @before = resources
      @first = time(1) do
        @compiler = Native.new(library)
        @first_sheet = @compiler.compile(SMALL, DEFS, SUFFIX)
      end
      @loaded = resources
      @repeat = @compiler.repeater(driver)
    end

    def check(source, expected, definitions = '', suffix = '_X')
      result = @compiler.compile(source, definitions, suffix)
      return if result == expected.b

      raise "#{source.inspect}: expected #{expected.inspect}, got #{result.inspect}"
    end

    def check_error(source, expected, definitions = '', capacity = 1024)
      args = @compiler.buffers(source, definitions, '_X', capacity + 8)
      args[-2].put_bytes(capacity, 'sentinel')
      args[-1] = capacity
      result = @compiler.call(args)
      raise "#{source.inspect}: wanted #{expected}, got #{result}" unless result == expected
      raise 'Overran output buffer' unless args[-2].get_bytes(capacity, 8) == 'sentinel'
    end

    def verify
      check('', '')
      check('.a,.b:hover{color:#fff;& .c:is(.d,:global(.safe)){margin:.5rem}}',
            '.a_X,.b_X:hover{color:#fff;& .c_X:is(.d_X,.safe){margin:.5rem}}')
      check('.a{&[title=".x"]:has(.b){content:".z{}";background:url(../img.png)}}',
            '.a_X{&[title=".x"]:has(.b_X){content:".z{}";background:url(../img.png)}}')
      check('/* .x{} */@media (width > 1.5rem){.café .a\\:b{--a: .b;}}',
            '/* .x{} */@media (width > 1.5rem){.café_X .a\\:b_X{--a: .b;}}')
      check('.a{@mixin outer from url("mixins.css");color:red;}',
            '.a_X{ padding:8px; & .b_X{} color:red;}',
            '@define-mixin m{old:1;} @define-mixin outer{ @mixin m; & .b{} }' \
            '@define-mixin m{padding:8px;}')
      check('.a{@mixin x;@mixin x;}', '.a{color:red;color:red;}', '@define-mixin x{color:red;}', '')
      check_error('.a{}', -1, '', 4)
      check_error('.a{}', -1, '', 0)
      check_error('.a{color:red', -2)
      check_error('/* unfinished', -2)
      check_error('.a{content:"unterminated}', -2)
      check_error('.a{@mixin unknown;}', -3)
      check_error('.a{@mixin x;}', -4, '@define-mixin x{@mixin y;}@define-mixin y{@mixin x;}')
      chain = (1..32).map { |i| "@define-mixin m#{i}{@mixin m#{i + 1};}" }.join
      check_error('.a{@mixin m1;}', -4, "#{chain}@define-mixin m33{color:red;}")
      check_error('@mixin x;' * 4097, -4, '@define-mixin x{}')
      body = 'padding:8px;' * 100
      check('.a{@mixin x;}', ".a_X{#{body}}", "@define-mixin x{#{body}}")
      check(SMALL, @first_sheet, DEFS, SUFFIX)
      plain = File.binread("#{ROOT}/app/disclosure/index.css")
      check(plain, plain, '', '')
    end

    def parallel
      # Check that calls with different bindings cannot overwrite each other's result.
      Array.new(4) do |i|
        Thread.new { 50.times { check('.same{}', ".same_#{i}{}", '', "_#{i}") } }
      end.each(&:value)
    end

    def corpus
      gem = File.binread("#{ROOT}/../../fixtures/dummy/vendor/gem1/lib/colors.mixin.css")
      sheets = Dir["#{ROOT}/app/**/*.module.css"].map do |file|
        definitions = file.end_with?('/session.module.css') ? gem : DEFS
        @compiler.compile(File.binread(file), definitions, SUFFIX)
      end
      sheets << @compiler.compile(SMALL, DEFS, SUFFIX) << @compiler.compile(LARGE, DEFS, SUFFIX)
      raise 'Unexpanded mixin' if sheets.any? { it.include?('@mixin') }

      Digest::SHA256.hexdigest(sheets.to_json)
    end

    def resources
      GC.start
      if File.directory?('/proc/self/task')
        return { rss_kib: File.read('/proc/self/status')[/^VmRSS:\s+(\d+)/, 1].to_i,
                 threads: Dir['/proc/self/task/*'].length }
      end

      rss = Open3.capture2('ps', '-o', 'rss=', '-p', Process.pid.to_s).first.to_i
      threads = Open3.capture2('ps', '-M', '-p', Process.pid.to_s).first.lines.size - 1
      { rss_kib: rss, threads: }
    end

    def time(count)
      allocations = GC.stat(:total_allocated_objects)
      start = Process.clock_gettime(Process::CLOCK_MONOTONIC, :nanosecond)
      yield
      elapsed = Process.clock_gettime(Process::CLOCK_MONOTONIC, :nanosecond) - start
      objects = GC.stat(:total_allocated_objects) - allocations
      { ns: elapsed.fdiv(count), ruby_objects: objects.fdiv(count) }
    end

    def timings(source)
      args = @compiler.buffers(source, DEFS, SUFFIX)
      length = @compiler.call(args)
      raise 'Unexpected compile error' if length.negative?

      count = 2000
      native = time(count) do
        raise 'Bad batch length' unless @repeat.call(count, args) == count * length
      end
      ffi = time(count) do
        count.times { raise 'Bad result length' unless @compiler.call(args) == length }
      end
      copied = time(count) do
        count.times { @compiler.compile(source, DEFS, SUFFIX) }
      end
      { bytes: source.bytesize, written: length, native:, ffi:, copied: }
    end

    def run
      verify
      digest = corpus
      cases = { empty: '', slot: SMALL, card: CARD, large: LARGE }
      times = cases.transform_values { timings(it) }
      after = resources
      parallel
      { digest:, times:, first: @first, before: @before, loaded: @loaded, after: }
    end
  end
end

# Match Puma preload: require the Ruby adapter in the parent, load native code only in a worker.
pid = fork { puts Flyrail::Measure.new(*ARGV).run.to_json }
exit Process.wait2(pid).last.exitstatus || 1
