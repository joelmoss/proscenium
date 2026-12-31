# frozen_string_literal: true

module Proscenium
  module Manifest
    # Change this with the shape of the manifest that Flyrail writes. One in another format is
    # reported as an older build when a page needs it.
    FLYRAIL_FORMAT = 2

    mattr_accessor :manifest, default: {}

    module_function

    # Built aside and assigned once, so a resolve during a load never sees a half-built manifest,
    # and a manifest that fails to parse leaves the previous one in place.
    def load!
      entries = {}

      if Proscenium.config.manifest_path.exist?
        data = JSON.parse(Proscenium.config.manifest_path.read)
        # A manifest the current backend cannot use must not raise here: assets:precompile boots the
        # app in order to replace it.
        entries = if data['flyrail'] == FLYRAIL_FORMAT
                    flyrail_entries(data['outputs'])
                  else
                    esbuild_entries(data['outputs'])
                  end
      end

      self.manifest = entries
    end

    # Flyrail records output paths relative to the public directory, and logical entry paths, so
    # nothing here depends on where the app or its gems are.
    def flyrail_entries(outputs)
      # Kept with the entries, so both are replaced at once.
      entries = { flyrail: true }
      outputs.each do |outpath, details|
        url = "/#{outpath}"
        if (members = details['stylesheets'])
          paths = members.map { File.join(File.dirname(url), it) }
          entries[[:stylesheets, paths.first]] = [paths, url]
          next
        end

        if details['flyrailSheet'] || details['modulepreload']
          base = File.dirname(url, 2)
          sheet = details['flyrailSheet']
          imports = Array(details['modulepreload']).map { File.join(base, it) }
          entries[[:flyrail, url]] = [sheet && File.join(base, sheet), imports]
        end

        # Rails looks a gem file up by its `@rubygems/` path, and any other file by its URL.
        ep = details['entryPoint']
        ep = ep.delete_prefix('/node_modules/') if ep.start_with?('/node_modules/@rubygems/')
        entries[ep] = [url]
      end
      entries
    end
    private_class_method :flyrail_entries

    def esbuild_entries(outputs)
      public_path = Rails.configuration.paths['public'].first
      entries = {}
      outputs.each do |outpath, details|
        next unless details.key?('entryPoint')

        ep = fs_path(details['entryPoint'])
        ep = BundledGems.virtual_path(ep) || ep.delete_prefix(Rails.root.to_s)
        entries[ep] = [
          "/#{fs_path(outpath).delete_prefix("#{public_path}/")}",
          details['cssBundle'] && fs_path(details['cssBundle']).delete_prefix(public_path)
        ].compact
      end
      entries
    end
    private_class_method :esbuild_entries

    # esbuild records absolute paths in the metafile in the form the platform produced. Left in
    # Windows form, every delete_prefix above failed, the manifest was keyed by full Windows
    # paths, and every lookup missed: the app served source paths instead of the digest URLs it
    # had just compiled, silently.
    def fs_path(path) = Utils.fs_path(path)

    # Empty, not nil or a lazy re-read: the runtime daemon relies on a reset manifest staying
    # empty until `load!`.
    def reset!
      self.manifest = {}
    end

    def [](key) = manifest[key]

    # The outputs of a script or stylesheet that a page asks for, or nil when it is served at
    # `url_path` itself.
    #
    # Flyrail does not compile on demand in production, so there a local file with no output raises
    # instead: its source URL would be a 404, or an output of the other backend. Remote URLs, files
    # in the public directory and other file types have no output to find.
    #
    # @param url_path [String] the resolved URL path, or a remote URL.
    # @param found [Array<String>, nil] the entry already looked up by the caller's own key.
    def page_outputs(url_path, found)
      return found unless Proscenium.flyrail? && Rails.env.production?
      return unless url_path.start_with?('/') && !url_path.start_with?('//')
      return unless url_path.end_with?(*Importer::JS_EXTENSIONS, *Importer::CSS_EXTENSIONS)

      if manifest[:flyrail]
        # A package is keyed by its URL, not by the specifier it was imported with, and a gem file
        # by its `@rubygems/` path.
        found ||= manifest[url_path] || manifest[url_path.delete_prefix('/node_modules/')]
        return found if found
      end
      return if File.file?(File.join(Rails.configuration.paths['public'].first, url_path))

      raise Error, missing_output(url_path)
    end

    def missing_output(url_path)
      path = Proscenium.config.manifest_path
      rebuild = 'run `RAILS_ENV=production bin/rails assets:precompile` and restart the app.'

      if manifest.empty?
        "Cannot serve #{url_path}: no Flyrail manifest was loaded from #{path}. " \
          "To fix it, #{rebuild}"
      elsif !manifest[:flyrail]
        "Cannot serve #{url_path}: the manifest at #{path} was written by esbuild or an older " \
          "Flyrail build. To replace it, #{rebuild}"
      else
        "Cannot serve #{url_path}: it is not in the Flyrail manifest at #{path}. Check that " \
          "`config.proscenium.precompile` matches the file, then #{rebuild}"
      end
    end
    private_class_method :missing_output
  end
end
