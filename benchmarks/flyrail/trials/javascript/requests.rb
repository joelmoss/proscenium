# frozen_string_literal: true

# Run with bin/rails runner -e development requests.rb CONFIG ENTRY. The route and compiler
# live only in this benchmark process. Neither the host app nor its middleware is edited.
require_relative 'module'
require 'rack/mock'

abort 'Development only' unless Rails.env.development?
config, entry = ARGV
abort 'Expected CONFIG ENTRY' unless config && entry

path = "/_flyrail/#{entry}.mjs"
warm = Flyrail::Compiler.new(config)
expected = warm.group(entry).fetch(path)
compiler = warm
endpoint = lambda do |_env|
  body = compiler.group(entry).fetch(path)
  [200, { 'content-type' => 'text/javascript', 'content-length' => body.bytesize.to_s }, [body]]
end
routes = Rails.application.routes
# Avoid the installed asset middleware claiming the .mjs URL before the benchmark runs.
routes.prepend { get '/flyrail-trial', to: endpoint }
Rails.application.reload_routes!
fetch = lambda do
  env = Rack::MockRequest.env_for('https://localhost/flyrail-trial', 'HTTP_HOST' => 'localhost')
  status, _, body = Rails.application.call(env)
  raise env['action_dispatch.exception'] if env['action_dispatch.exception']

  abort "Unexpected response: #{status}" unless status == 200

  result = +''
  body.each { result << it }
  abort 'Different response body' unless result.b == expected.b
ensure
  body.close if body.respond_to?(:close)
end
fetch.call
samples = { clean: [], warm: [] }
9.times do |index|
  order = index.even? ? %i[clean warm] : %i[warm clean]
  order.each do |mode|
    compiler = mode == :warm ? warm : Flyrail::Compiler.new(config)
    start = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    fetch.call
    elapsed = Process.clock_gettime(Process::CLOCK_MONOTONIC) - start
    samples[mode] << (elapsed * 1000)
  end
end
puts JSON.generate(samples.transform_values { it.sort.fetch(4) })
