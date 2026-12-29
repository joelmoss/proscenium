# frozen_string_literal: true

module Flyrail
  # No Proscenium railtie, compiler, engine, node_modules or asset sources in this Rails worker.
  # Select releases by step so the browser can keep the same origin and cache across edits.
  module Published
    def self.install(root, release)
      # Bundler evaluates the local gemspec, which requires proscenium/version on its own.
      raise 'Expected production' unless Rails.env.production?
      raise 'Unexpected compiler' if defined?(Proscenium::Builder) || defined?(Flyrail::Identity)

      views = root.join('app/views/pages')
      views.mkpath
      FileUtils.cp(File.join(__dir__, 'identity.html.erb'), views)
      FileUtils.cp_r(release.join('public'), root)
      config = Application.config
      config.public_file_server.headers = {
        'cache-control' => 'public, max-age=31536000, immutable'
      }
      config.x.releases = JSON.parse(release.join('manifest.json').read)
      PagesController.prepend(self)
    end

    def index
      release = Application.config.x.releases.fetch(params.fetch(:step))
      @classes = release.fetch('classes')
      @script = release.fetch('script')
      @links = release.fetch(params.fetch(:mode))
      response.headers['Cache-Control'] = 'no-cache'
      render 'pages/identity', layout: false
    end
  end
end
