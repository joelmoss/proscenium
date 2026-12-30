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
require_relative '../../../../fixtures/dummy/config/application'

if ARGV.first.start_with?('published')
  require 'tmpdir'
  directory = Dir.mktmpdir('flyrail-', Rails.root.join('public'))
  at_exit { FileUtils.remove_entry(directory) }
  Proscenium.config.output_dir = "/#{File.basename(directory)}"
  Proscenium.config.precompile = Set[
    './app/views/layouts/bare.{js,css}', './app/views/bare_pages/flyrail.{js,module.css}'
  ]
  Rails.application.config.before_initialize { Rails.application.config.eager_load = false }
end
require_relative '../../../../fixtures/dummy/config/environment'
if ARGV.first.start_with?('published')
  require 'rake'
  Rails.application.load_tasks
  Rake::Task['assets:precompile'].invoke
  if ARGV.first == 'published-separate'
    path = Proscenium.config.manifest_path
    manifest = JSON.parse(path.read)
    manifest.fetch('outputs').delete_if { |_, output| output.key?('stylesheets') }
    path.write(JSON.generate(manifest))
  end
  Proscenium::Manifest.load!
end

server = Puma::Server.new(Rails.application, nil, { min_threads: 1, max_threads: 4 })
server.add_tcp_listener('127.0.0.1', 0)
server.run
begin
  info = { port: server.connected_ports.fetch(0), ruby: RUBY_DESCRIPTION, rails: Rails.version,
           environment: Rails.env, yjit: defined?(RubyVM::YJIT) && RubyVM::YJIT.enabled? }
  IO.new(3, 'w').tap { it.puts(JSON.generate(info)) }.close
  $stdin.read
ensure
  server.stop(true)
  if ARGV.first != 'esbuild' && !Proscenium::Builder.autoload?(:Request)
    abort 'The Rails page loaded esbuild'
  end
end
