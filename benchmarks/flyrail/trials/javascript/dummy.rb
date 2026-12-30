# frozen_string_literal: true

require 'ffi'
require 'puma'

if ARGV.first == 'esbuild'
  ENV.delete('FLYRAIL_LIBRARY')
else
  ENV['FLYRAIL_LIBRARY'] = File.expand_path(
    "../../../../tmp/flyrail-js/release/#{FFI.map_library_name('flyrail_js')}", __dir__
  )
end
require_relative '../../../../fixtures/dummy/config/environment'

server = Puma::Server.new(Rails.application, nil, { min_threads: 1, max_threads: 4 })
server.add_tcp_listener('127.0.0.1', 0)
server.run
begin
  IO.new(3, 'w').tap { it.puts(server.connected_ports.fetch(0)) }.close
  $stdin.read
ensure
  server.stop(true)
  if ARGV.first != 'esbuild' && !Proscenium::Builder.autoload?(:Request)
    abort 'The Rails page loaded esbuild'
  end
end
