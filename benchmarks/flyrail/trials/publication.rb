# frozen_string_literal: true

require_relative 'identity'

module Flyrail
  # Benchmark only. Reuse the development graph, fragment compiler and JSX adapter. The
  # publisher replaces each local asset path before the graph computes the entry version.
  class Publication < Identity
    def initialize(library, font, directory)
      @directory = directory
      @assets = directory.join('public/assets')
      @assets.mkpath
      # Random entry names can change esbuild's choice of minified identifiers. Each builder
      # owns a temporary Rails root, so the relative path can stay fixed across releases.
      @scripts = Rails.root.join('flyrail-entry').tap(&:mkpath)
      super(Application.instance, library, false, font) do |path, bytes|
        emit(File.basename(path), bytes)
      end
    end

    def write(steps)
      manifest = steps.to_h { |step| [step, release(step)] }
      @directory.join('manifest.json').write(JSON.generate(manifest))
    end

    private

    def release(step)
      cards = fixture.advance(step)
      classes = cards.transform_values do |file|
        path = fixture.public_path("/#{file.relative_path_from(Rails.root)}")
        "card#{suffix(path)}"
      end
      inputs = @graph.snapshot(ROOTS).inputs
      styles = inputs.values.map { |path, source, defs| fragment(path, source, defs).first }
      script = bundle_script('/app/identity/index.jsx', @scripts)
      { classes:, script: emit('index.js', script),
        separate: styles.map { emit('style.css', it) },
        combined: [emit('style.css', styles.join("\n"))] }
    end

    def emit(name, bytes)
      ext = File.extname(name)
      filename = "#{name.delete_suffix(ext)}-#{Digest::SHA256.hexdigest(bytes)}#{ext}"
      file = @assets.join(filename)
      file.binwrite(bytes) unless file.exist?
      "/assets/#{filename}"
    end
  end
end
