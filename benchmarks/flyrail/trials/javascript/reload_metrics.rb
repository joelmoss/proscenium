# frozen_string_literal: true

# One page at a time, with concurrent asset requests. Durations can overlap: the sum is work
# across requests, not the elapsed time the browser waited. Count actual 304s before Chromium
# combines a cached response body with the new headers and reports a 200 to Playwright.
class ReloadMetrics
  def initialize(app)
    @app = app
    @lock = Mutex.new
    @stats = empty
    ActiveSupport::Notifications.monotonic_subscribe('build.proscenium') do |_, start, finish, *|
      ms = (finish - start) * 1000
      @lock.synchronize do
        @stats[:builds] += 1
        @stats[:build_ms] += ms
        @stats[:longest_ms] = ms if ms > @stats[:longest_ms]
      end
    end
  end

  def call(env)
    if env['PATH_INFO'] == '/__metrics'
      stats = @lock.synchronize { @stats.tap { @stats = empty } }
      return [200, { 'content-type' => 'application/json' }, [JSON.generate(stats)]]
    end

    response = @app.call(env)
    if response[1]['x-proscenium-middleware']
      @lock.synchronize do
        @stats[:requests] += 1
        @stats[:revalidated] += 1 if response[0] == 304
      end
    end
    response
  end

  private

  def empty = { requests: 0, revalidated: 0, builds: 0, build_ms: 0, longest_ms: 0 }
end
