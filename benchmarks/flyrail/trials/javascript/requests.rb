# frozen_string_literal: true

# Run in the app with bin/rails runner -e development requests.rb CONFIG ENTRY.
# The switch is local to this benchmark process. Both builds receive the same asset request.
require 'proscenium/flyrail/compiler'
require 'rack/mock'
require 'open3'

abort 'Development only' unless Rails.env.development?
config, entry = ARGV
abort 'Expected CONFIG ENTRY' unless config && entry

module Flyrail
  module Comparison
    def call(env)
      return super unless (build = env['flyrail.build'])

      body = build.call
      [200, { 'content-type' => 'text/javascript', 'content-length' => body.bytesize.to_s }, [body]]
    end
  end
end

Proscenium::Middleware.prepend(Flyrail::Comparison)
path = "/_flyrail/#{entry}.mjs"
warm = Proscenium::Flyrail::Compiler.new(config)
expected = warm.group(entry).fetch(path)
compiler = warm
build = -> { compiler.group(entry).fetch(path) }
fetch = lambda do |mode|
  env = Rack::MockRequest.env_for("https://localhost/#{entry}", 'HTTP_HOST' => 'localhost')
  env['flyrail.build'] = build unless mode == :proscenium
  status, headers, body = Rails.application.call(env)
  abort "#{mode}: unexpected status #{status}" unless status == 200
  abort 'Expected JavaScript' unless headers['content-type'].include?('javascript')

  result = +''
  body.each { result << it }
  abort 'Empty asset' if result.empty?

  result.b
ensure
  body.close if body.respond_to?(:close)
end
references = { proscenium: fetch.call(:proscenium), clean: expected.b, warm: expected.b }
samples = references.transform_values { [] }
9.times do |index|
  samples.keys.rotate(index).each do |mode|
    compiler = mode == :clean ? Proscenium::Flyrail::Compiler.new(config) : warm
    start = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    result = fetch.call(mode)
    elapsed = Process.clock_gettime(Process::CLOCK_MONOTONIC) - start
    abort "#{mode}: different response body" unless result == references.fetch(mode)

    samples[mode] << (elapsed * 1000)
  end
end
puts JSON.generate(ms: samples.transform_values { it.sort.fetch(4) },
                   bytes: references.transform_values(&:bytesize))

if ENV['FLYRAIL_TOOLTIP_PROBE'] == '1'
  input = JSON.generate(references.slice(:proscenium, :warm).transform_values do |source|
    source.dup.force_encoding(Encoding::UTF_8)
  end)
  result, status = Open3.capture2('node', File.join(__dir__, 'tooltips.mjs'), stdin_data: input)
  abort 'Tooltip comparison failed' unless status.success?

  puts result
end
