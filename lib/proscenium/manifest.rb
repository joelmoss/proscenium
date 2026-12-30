# frozen_string_literal: true

module Proscenium
  module Manifest
    mattr_accessor :manifest, default: {}

    module_function

    # Built aside and assigned once, so a resolve during a load never sees a half-built manifest,
    # and a manifest that fails to parse leaves the previous one in place.
    def load!
      public_path = Rails.configuration.paths['public'].first
      entries = {}

      if Proscenium.config.manifest_path.exist?
        JSON.parse(Proscenium.config.manifest_path.read)['outputs'].each do |outpath, details|
          outpath = fs_path(outpath).delete_prefix "#{public_path}/"
          if (members = details['stylesheets'])
            paths = members.map { File.join('/', File.dirname(outpath), it) }
            entries[[:stylesheets, paths.first]] = [paths, "/#{outpath}"]
            next
          end
          next unless details.key?('entryPoint')

          if details['flyrailSheet'] || details['modulepreload']
            base = File.dirname("/#{outpath}", 2)
            sheet = details['flyrailSheet']
            imports = Array(details['modulepreload']).map { File.join(base, it) }
            entries[[:flyrail, "/#{outpath}"]] = [sheet && File.join(base, sheet), imports]
          end
          ep = fs_path(details['entryPoint'])
          ep = BundledGems.virtual_path(ep) || ep.delete_prefix(Rails.root.to_s)

          entries[ep] = [
            "/#{outpath}",
            details['cssBundle'] && fs_path(details['cssBundle']).delete_prefix(public_path)
          ].compact
        end
      end

      self.manifest = entries
    end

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
  end
end
