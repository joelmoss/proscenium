# frozen_string_literal: true

require 'ffi'
require 'rails'
require 'action_controller/railtie'
require 'action_view/railtie'
require 'proscenium'
require 'puma'
require 'rake'
require_relative '../../application'

# Report the worker high water mark immediately after the build, before starting Puma.
# getrusage writes two timevals and fourteen longs on 64-bit macOS and Linux.
module ResidentMemory
  extend FFI::Library

  ffi_lib FFI::Library::LIBC
  attach_function :getrusage, %i[int pointer], :int

  def self.peak_bytes
    unless FFI.type_size(:long) == 8 && (FFI::Platform.mac? || FFI::Platform::OS == 'linux')
      raise 'Expected 64-bit macOS or Linux'
    end

    usage = FFI::MemoryPointer.new(:long, 18)
    raise SystemCallError, FFI.errno unless getrusage(0, usage).zero?

    usage.get_long(32) * (FFI::Platform.mac? ? 1 : 1024)
  end
end

backend, directory = ARGV
app = Flyrail::Application
app.config.root = Pathname(directory).realpath
config = app.config.proscenium
# Neither compiler's assets name their maps, so the served code is comparable in both modes.
maps = ENV['PRIVATE_MAPS'] == '1'
if backend == 'flyrail'
  config.flyrail_source_maps = maps
  config.compiler = :flyrail
  config.flyrail_group_entries = ARGV.include?('--group')
  config.flyrail_versioned_modules = ARGV.include?('--versions') || !ARGV.include?('--dev')
else
  config.esbuild_source_maps = maps ? 'external' : 'none'
end
config.aliases = { 'react/jsx-runtime' => '/app/runtime.js' }
config.aliases['react/jsx-dev-runtime'] = '/app/dev-runtime.js' if Rails.env.development?
config.precompile = Dir.glob('./app/*/index.{js,css}', base: app.config.root).to_set
if ARGV.include?('--versions')
  app.config.content_security_policy do |policy|
    policy.script_src :self
  end
  app.config.content_security_policy_nonce_generator = ->(_) { SecureRandom.base64(16) }
end
app.initialize!
app.routes.draw { get '/:page', to: 'flyrail/pages#index', constraints: { page: /catalog|board/ } }
before = ResidentMemory.peak_bytes
elapsed = 0
if Rails.env.production? && !ARGV.include?('--serve-only')
  app.load_tasks
  Rake::Task['environment'].invoke
  before = ResidentMemory.peak_bytes
  if ARGV.include?('--profile')
    require_relative 'rebuilds'
    profile = Rebuilds.measure
  else
    started = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    Rake::Task['assets:precompile'].invoke
    elapsed = Process.clock_gettime(Process::CLOCK_MONOTONIC) - started
  end
  Proscenium::Manifest.load!
end
peak = ResidentMemory.peak_bytes
worker = app.instance
if ARGV.include?('--dev')
  require_relative 'reload_metrics'
  worker = ReloadMetrics.new(worker)
end
server = Puma::Server.new(worker, nil, { min_threads: 1, max_threads: 4 })
server.add_tcp_listener('127.0.0.1', 0)
server.run
begin
  info = { port: server.connected_ports.fetch(0), ruby: RUBY_DESCRIPTION, rails: Rails.version,
           yjit: defined?(RubyVM::YJIT) && RubyVM::YJIT.enabled?, build_ms: elapsed * 1000,
           before_bytes: before, peak_bytes: peak }
  info[:profile] = profile if profile
  IO.new(3, 'w').tap { it.puts(JSON.generate(info)) }.close
  $stdin.read
ensure
  server.stop(true)
end
