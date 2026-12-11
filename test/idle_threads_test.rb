# frozen_string_literal: true

require 'test_helper'
require 'open3'

# Go never ends a thread by itself, so a Puma worker that had used the library kept about
# GOMAXPROCS idle threads for life, and enough workers exhausted a container's task limit (#182).
# Run in a subprocess, as the threads in this one depend on what the suite happened to run first.
#
# Go's own threads are counted with the library's go_threads, because the process count also holds
# Ruby's, which vary by Ruby version and machine. That count is read only at fixed points: each
# read is a call into Go, and back-to-back calls on a loaded machine started threads of their own.
class Proscenium::IdleThreadsTest < ActiveSupport::TestCase
  ROOT = Pathname.new(__dir__).join('..').expand_path

  SCRIPT = <<~'RUBY'
    require 'json'
    require 'proscenium/builder'

    request = Proscenium::Builder::Request
    config = FFI::MemoryPointer.from_string(
      { RootPath: File.expand_path('fixtures/dummy'), OutputDir: 'public/assets', Environment: 3,
        Bundle: true }.to_json
    )
    build = lambda do
      result = request.build_to_string('lib/foo.js', config)
      abort result[:response].read_string unless result[:success]
    end
    threads = lambda do
      if File.directory?('/proc/self/task')
        Dir['/proc/self/task/*'].size
      else
        `ps -M -p #{Process.pid}`.lines.size - 1
      end
    end
    now = -> { Process.clock_gettime(Process::CLOCK_MONOTONIC) }

    # What Go runs with no work done: the floor its idle threads must come back to.
    floor = request.go_threads

    5.times { build.call }
    go_busy = request.go_threads
    busy = peak = idle = threads.call

    # The release starts 30 seconds after the last build (threadReleaseDelay in main.go) and tries
    # again every 5 seconds while it frees threads (releaseRetryDelay). Wait past the first, then
    # until the process count has held for longer than a retry, so the releases have finished before
    # Go's count is read: a thread ending on its own before then must not end the wait.
    built_at = now.call
    changed_at = built_at
    while now.call - built_at < 75 && (now.call - built_at < 31 || now.call - changed_at < 6)
      sleep 0.1
      count = threads.call
      peak = [peak, count].max
      next if count == idle

      idle = count
      changed_at = now.call
    end
    go_idle = request.go_threads

    build.call
    print "#{floor} #{go_busy} #{go_idle} #{busy} #{peak}"
  RUBY

  it 'ends idle Go threads, and still builds afterwards' do
    skip 'counts threads with /proc or ps' if Gem.win_platform?

    out, err, status = Open3.capture3({ 'GOMAXPROCS' => '32' }, RbConfig.ruby, '-I', 'lib',
                                      '-e', SCRIPT, chdir: ROOT.to_s)

    assert_predicate status, :success?, err

    floor, go_busy, go_idle, busy, peak = out.split.map(&:to_i)
    counts = "Go: #{floor} before any build, #{go_busy} while busy, #{go_idle} once idle"

    # Two to spare: on an idle machine a release now and then left two idle threads it could not end
    # (15 went to 8 where Go started with 6), though without one Go kept every thread it started.
    assert_operator go_busy, :>, floor + 2,
                    "the builds started too few Go threads to end. #{counts}"
    assert_operator go_idle, :<=, floor + 2, counts
    # A thread Go cannot start is fatal, so ending threads must not first need more of them: at a
    # container's task limit, that killed the worker.
    assert_operator peak, :<=, busy + 1, "#{busy} threads while busy, #{peak} while ending them"
  end
end
