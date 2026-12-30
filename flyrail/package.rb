# frozen_string_literal: true

require 'fileutils'
require 'json'
require 'rubygems/package'
require 'tmpdir'

Dir.chdir(__dir__)
target = File.expand_path('../tmp/flyrail-js')
output = File.expand_path('../pkg')
FileUtils.mkdir_p(output)
metadata = JSON.parse(IO.popen(%w[cargo metadata --format-version 1 --locked --no-deps], &:read))
version = metadata.fetch('packages').fetch(0).fetch('version')
system('cargo', 'build', '--locked', '--release', '--features', 'rails', '--lib',
       '--target-dir', target, exception: true)
host = Gem::Platform.local
# RubyGems reports the Darwin kernel version on the build host. Do not pin the gem to it.
platform, library = case host.os
                    when 'darwin'
                      ["#{host.cpu}-darwin", 'libflyrail_js.dylib']
                    when 'linux'
                      unless host.version == 'gnu' || RbConfig::CONFIG['host_os'].include?('gnu')
                        abort 'Expected a glibc Ruby for the Linux GNU package'
                      end
                      ["#{host.cpu}-linux-gnu", 'libflyrail_js.so']
                    when 'mingw', 'mingw32'
                      [host.to_s, 'flyrail_js.dll']
                    else
                      abort "Unsupported platform: #{host}"
                    end

Dir.mktmpdir('flyrail-gem') do |stage|
  Dir.chdir(stage) do
    FileUtils.mkdir_p('lib/flyrail')
    FileUtils.cp(File.join(target, 'release', library), 'lib/flyrail')
    FileUtils.cp(File.expand_path('../LICENSE.txt', __dir__), '.')
    File.write('lib/flyrail.rb', <<~RUBY)
      # frozen_string_literal: true

      module Flyrail
        VERSION = #{version.inspect}
        LIBRARY = File.expand_path('flyrail/#{library}', __dir__)
      end
    RUBY
    spec = Gem::Specification.new do |gem|
      gem.name = 'flyrail'
      gem.version = version
      gem.platform = platform
      gem.authors = ['Joel Moss']
      gem.summary = 'Native Flyrail asset compiler for Proscenium'
      gem.homepage = 'https://github.com/joelmoss/proscenium'
      gem.license = 'MIT'
      gem.metadata['rubygems_mfa_required'] = 'true'
      gem.required_ruby_version = '>= 3.4.0'
      gem.required_rubygems_version = '>= 3.3.22'
      gem.files = ['LICENSE.txt', 'lib/flyrail.rb', "lib/flyrail/#{library}"]
    end
    FileUtils.mv(Gem::Package.build(spec), output)
  end
end
