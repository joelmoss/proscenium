# frozen_string_literal: true

require 'active_support'
require 'active_support/file_update_checker'
require 'digest'
require 'json'
require 'pathname'
require 'tmpdir'
require_relative 'input_cache'
require_relative 'versions'

# Untimed correctness probes except for the cost of polling the Rails checker itself. No app
# watcher or background process is needed to run the browser trial.
Dir.mktmpdir('flyrail-checks') do |dir|
  root = Pathname(dir)
  mixin = root.join('shared.css')
  mixin.write('radius: 7px')
  paths = Array.new(500) { |i| "/m#{i}.module.css" }
  files = paths.map do |path|
    file = File.join(dir, path)
    File.write(file, 'width: 5rem')
    file
  end
  sources = Flyrail::InputCache.new(root, paths.to_h { [it, mixin] })
  first = sources.snapshot(paths)
  # Give the checker deterministic timestamps. A normal change advances the maximum, then
  # two same-size edits restore their mtimes and produce no further callback.
  before = Time.now - 60
  watched = [*files, mixin.to_s]
  File.utime(before, before, *watched)
  notifications = 0
  checker = ActiveSupport::FileUpdateChecker.new(watched) { notifications += 1 }
  poll = Array.new(21) do
    start = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    checker.execute_if_updated
    (Process.clock_gettime(Process::CLOCK_MONOTONIC) - start) * 1000
  end
  File.write(files.last, 'width: 6rem')
  File.utime(before + 1, before + 1, files.last)
  checker.execute_if_updated
  raise 'Expected one Rails notification' unless notifications == 1

  sources.snapshot(paths)
  File.write(files.first, 'width: 7rem')
  File.utime(before, before, files.first)
  checker.execute_if_updated
  edited = sources.snapshot(paths)
  raise 'Missed in-place edit' unless edited.inputs.fetch(paths.first)[1] == 'width: 7rem'
  raise 'Snapshot was mutated' unless first.inputs.fetch(paths.first)[1] == 'width: 5rem'

  replacement = root.join('replacement')
  replacement.write('radius: 8px')
  File.utime(before, before, replacement)
  replacement.rename(mixin)
  checker.execute_if_updated
  replaced = sources.snapshot(paths)
  raise 'Missed mixin replacement' unless replaced.inputs.values.all? { it[2] == 'radius: 8px' }
  raise 'Unexpected mixin work' unless replaced.reads == 1 && replaced.digests == paths.size

  # Stop a real render after its first module. Replace that module and the mixin on the main
  # thread before the render reads its second module. The captured page must not mix revisions.
  paused = Queue.new
  resume = Queue.new
  passes = 0
  sequence = Enumerator.new do |out|
    passes += 1
    out << paths.first
    if passes == 1
      paused << true
      resume.pop
    end
    out << paths.last
  end
  render = Thread.new { sources.snapshot(sequence) }
  paused.pop
  File.write(files.first, 'width: 8rem')
  mixin.write('radius: 9px')
  resume << true
  captured = render.value.inputs
  raise 'Mixed module versions' unless captured.fetch(paths.first)[1] == 'width: 8rem'
  raise 'Mixed mixin versions' unless captured.values.all? { it[2] == 'radius: 9px' }
  raise 'Did not restart capture' unless passes == 2

  puts JSON.generate(watched: watched.size, poll_ms: poll.sort[10], notifications:, passes:)
end
