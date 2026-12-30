# frozen_string_literal: true

require 'json'

# Resolves a gem's imports with Flyrail in an app that a real package manager installed, without
# compiling what they lead to: React and ms are CommonJS, which Flyrail refuses.
class FlyrailLayout
  # `roots` and `contexts` map gem names to directories, as Proscenium passes them. Everything else
  # is the configuration that Proscenium itself gives the compiler.
  def initialize(app, roots:, contexts:)
    @app = app
    config = JSON.parse(Proscenium::Flyrail.configuration(0))
    config.update('root' => app, 'project_root' => app, 'gems' => roots, 'contexts' => contexts,
                  'aliases' => {}, 'external' => [])
    @compiler = Proscenium::Flyrail::Compiler.new(JSON.generate(config))
  end

  # The app-relative path of each file that the gem's index.js imports from node_modules.
  def imports(gem)
    result = @compiler.test_module("/node_modules/@rubygems/#{gem}/index.js", map: false)
    paths = result.fetch('imports').keys.map do |url|
      raise "unsigned import #{url}" unless (path = Proscenium::Flyrail.verified_path(url))
      raise "#{url} is not in the compiled code" unless result.fetch('code').include?(url)

      path.delete_prefix('/')
    end
    paths.reject { it.start_with?('node_modules/@rubygems/') }.sort
  end

  # The version of the installed package that holds `path`, from its package.json.
  def version(path)
    dir = File.dirname(File.join(@app, path))
    JSON.parse(File.read(File.join(dir, 'package.json'))).fetch('version')
  end

  # The compiler's message for a file it does not compile, or nil when it does.
  def refusal(path)
    @compiler.test_module("/#{path}", map: false)
    nil
  rescue Proscenium::Flyrail::Compiler::Failure => e
    e.message
  end
end
