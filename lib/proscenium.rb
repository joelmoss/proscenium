# frozen_string_literal: true

require 'active_support'
require_relative 'proscenium/error'
# Required rather than autoloaded: the model's files are also required directly (by the CLI), and
# one that defined Contexts first would leave its autoloads unregistered.
require_relative 'proscenium/contexts'

module Proscenium
  extend ActiveSupport::Autoload

  # Rails' default asset directories. Nothing in Proscenium reads this; it is public, and its
  # removal waits on a release note (H-3 in docs/AUDIT.md, closed as not planned in #92).
  DEFAULT_RAILS_ASSET_PATHS = {
    stylesheet: 'app/assets/stylesheets/',
    javascript: 'app/javascript/'
  }.freeze

  FILE_EXTENSIONS = ['js', 'mjs', 'ts', 'jsx', 'tsx', 'css', 'js.map', 'mjs.map', 'jsx.map',
                     'ts.map', 'tsx.map', 'css.map'].freeze
  # A gem dependency context's own node_modules holds the copy of a package the linker nested
  # there, when the gem pins a version the app's does not satisfy (#154).
  ALLOWED_DIRECTORIES = 'app,lib,config,node_modules,.proscenium/packages/*/node_modules'
  VENDOR_PATH_GLOB = '/vendor/**.{js,css}'
  APP_PATH_GLOB = "/{#{ALLOWED_DIRECTORIES}}/**.{#{FILE_EXTENSIONS.join(',')}}".freeze
  GEMS_PATH_GLOB = "/node_modules/@rubygems/**.{#{FILE_EXTENSIONS.join(',')}}".freeze
  CHUNKS_PATH = %r{^/_asset_chunks/}

  # Environment variables that should always be passed to the builder.
  DEFAULT_ENV_VARS = Set['RAILS_ENV', 'NODE_ENV'].freeze

  autoload :SourcePath
  autoload :Utils
  autoload :Monkey
  autoload :Middleware
  autoload :Manifest
  autoload :EnsureLoaded
  autoload :SideLoad
  autoload :CssModule
  autoload :Helper
  autoload :Builder
  autoload :Flyrail
  autoload :Importer
  autoload :Resolver
  autoload :BundledGems

  class Deprecator
    def deprecation_warning(name, message, _caller_backtrace = nil)
      msg = "`#{name}` is deprecated and will be removed in a near future release of Proscenium"
      msg << " (#{message})" if message
      Kernel.warn msg
    end
  end

  class MissingAssetError < Error
    def initialize(path)
      super
      @path = path
    end

    def message
      "The asset '#{@path}' was not found."
    end
  end

  class PathResolutionFailed < Error
    def initialize(path)
      @path = path
      super
    end

    def message
      "Path #{@path.inspect} cannot be resolved"
    end
  end

  class << self
    def config
      @config ||= Railtie.config.proscenium
    end

    def root
      Railtie.root
    end

    def flyrail? = config.compiler == :flyrail

    # The environment variable names declared in `config.proscenium.env_vars`.
    #
    # Each name becomes the constant `proscenium.env.<NAME>`, so one that is not a JS identifier
    # would fail every build, or with a dot define a nested path. Checked whether or not the
    # variable is set, so a bad name fails the first build everywhere, not only where it is set.
    #
    # Only the ASCII rules are checked, on the raw bytes: Ruby's Unicode tables differ from the
    # compiler's by Ruby version, so non-ASCII characters are left for the compiler to judge, and
    # the bytes cannot raise an encoding error. An empty name passes, and `ENV.slice` drops it.
    def env_var_names
      names = Array(config.env_vars).map(&:to_s)
      if (invalid = names.select { |name| name.b.match?(/\A\d|[^\w$\x80-\xff]/n) }).any?
        raise ArgumentError, 'config.proscenium.env_vars must be JavaScript identifiers, but got ' \
                             "#{invalid.map(&:inspect).join(', ')}"
      end

      names
    end
  end
end

require 'proscenium/railtie'
