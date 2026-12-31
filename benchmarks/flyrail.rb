# frozen_string_literal: true

module Benchmarks
  class Flyrail
    def initialize
      # Start each measured worker in a new interpreter, never by forking a loaded Go runtime.
      driver = File.join(__dir__, 'flyrail/run.mjs')
      exec({ 'RUBY' => RbConfig.ruby }, 'node', driver, *ARGV.drop(1))
    end
  end
end
