# frozen_string_literal: true

require 'active_support/core_ext/file/atomic'

module Proscenium
  module Flyrail
    module Publication
      module_function

      def write
        unless Rails.env.production?
          raise Error, 'Use RAILS_ENV=production for Flyrail precompilation'
        end

        config = Proscenium.config
        compiler = Flyrail.compiler(precompiled: true)
        entries = config.precompile.flat_map do |pattern|
          Dir.glob(pattern, base: Rails.root).map { "/#{it.delete_prefix('./')}" }
        end.uniq
        raise Error, 'No Flyrail entries matched config.proscenium.precompile' if entries.empty?

        styles, scripts = entries.partition { it.end_with?('.css') }
        files = scripts.empty? ? {} : compiler.group(*scripts)
        companions = JSON.parse(files.delete('/companions.json') || '[]').to_h
        imports = JSON.parse(files.delete('/imports.json') || '{}')
        names = scripts.empty? ? {} : JSON.parse(files.delete('/entries.json'))
        maps = {}
        files.delete_if do |name, body|
          maps[name.delete_suffix('.map')] = body if name.end_with?('.map')
        end
        chunks = files.keys.index_by { File.basename(it) }
        names.transform_values! { chunks.fetch(File.basename(it)) }
        styles.map! { compiler.resolve(it).first }.uniq!
        styles.each do |path|
          if config.flyrail_source_maps
            sheet, _revision, map = compiler.asset(path, stylesheet: true, map: true)
          else
            sheet = compiler.stylesheet(path)
          end
          digest = Digest::SHA256.new.update(path).update("\0").update(sheet)
          name = "/styles/#{digest.hexdigest}.css"
          files[name] = sheet
          maps[name] = map if map
          names[path] = name
        end

        # Keep individual files for pages that register only part of a group or a different
        # cascade. Bound the extra output to one more copy of each stylesheet.
        groups = {}
        styles.sort.each_slice(16) do |paths|
          next if paths.one?

          members = paths.map { names.fetch(it) }
          sheets = files.fetch_values(*members)
          next unless Sheets.combinable?(sheets)

          name = "/styles/#{Digest::SHA256.hexdigest(members.join)}.css"
          files[name] = sheets.join("\n")
          parts = maps.values_at(*members)
          map = Sheets.combine_maps(sheets, parts) if parts.all?
          maps[name] = map if map
          groups[name] = members.map { File.basename(it) }
        end

        index = save_maps(maps) if config.flyrail_source_maps

        # The manifest names outputs by their path in the public directory and entries by their
        # logical path, so an app built in one directory can be served from another.
        public_path = Rails.configuration.paths['public'].first
        public_base = config.output_path.relative_path_from(public_path)

        # Publish dependency versions first. An open page can still request its old lazy chunks.
        files.each { |name, code| save(config.output_path.join(name.delete_prefix('/')), code) }
        outputs = names.to_h do |path, name|
          details = { entryPoint: path }
          key = "./#{File.basename(name)}"
          if (sheet = companions[key])
            details[:flyrailSheet] = sheet.delete_prefix('../')
          end
          if imports.key?(key)
            seen = Set[key]
            queue = [key]
            queue.each do |source|
              imports[source]&.each { |dep| queue << dep if seen.add?(dep) }
            end
            details[:modulepreload] = queue.drop(1).map do |dep|
              chunks.fetch(File.basename(dep)).delete_prefix('/')
            end
          end
          [public_base.join(name.delete_prefix('/')).to_s, details]
        end
        groups.each do |name, members|
          outputs[public_base.join(name.delete_prefix('/')).to_s] = { stylesheets: members }
        end

        # Move the private index with the manifest. Without maps, an old index would describe
        # a build that is no longer live.
        latest = maps_root.join('latest.json')
        FileUtils.rm_f(latest) unless index
        File.atomic_write(config.manifest_path) do |file|
          file.write(JSON.generate(flyrail: Manifest::FLYRAIL_FORMAT, outputs:))
        end
        File.atomic_write(latest) { it.write(index) } if index
      end

      # Maps can change while the code and its URL stay the same, such as after editing a comment.
      # Name each map by its content and keep an index for every build. Returns the new index.
      def save_maps(maps)
        assets = maps.sort.to_h do |name, body|
          file = "#{Digest::SHA256.hexdigest(body)}.map"
          save(maps_root.join(file), body)
          [name, file]
        end
        build = Digest::SHA256.hexdigest(JSON.generate(assets))
        index = JSON.generate(build:, assets:)
        save(maps_root.join("builds/#{build}.json"), index)
        index
      end

      def maps_root = Rails.root.join('tmp/flyrail/maps')

      # The path identifies the content, so an existing file is already correct.
      def save(target, body)
        return if target.exist?

        target.dirname.mkpath
        File.atomic_write(target) { it.binmode.write(body) }
      end
    end
  end
end
