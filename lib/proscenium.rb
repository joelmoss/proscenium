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
  end
end

require 'proscenium/railtie'
