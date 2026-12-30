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
        compiler = Flyrail.compiler
        entries = config.precompile.flat_map do |pattern|
          Dir.glob(pattern, base: Rails.root).map { "/#{it.delete_prefix('./')}" }
        end.uniq
        raise Error, 'No Flyrail entries matched config.proscenium.precompile' if entries.empty?

        styles, scripts = entries.partition { it.end_with?('.css') }
        files = scripts.empty? ? {} : compiler.group(*scripts)
        companions = JSON.parse(files.delete('/companions.json') || '[]').to_h
        imports = JSON.parse(files.delete('/imports.json') || '{}')
        files.delete_if do |name, body|
          next false unless name.end_with?('.map')

          target = Rails.root.join('tmp/flyrail/maps', name.delete_prefix('/'))
          target.dirname.mkpath
          File.atomic_write(target) { it.binmode.write(body) }
          true
        end
        chunks = files.keys.index_by { File.basename(it) }
        names = scripts.to_h do |path|
          suffix = path.end_with?('.jsx') ? '.jsx.mjs' : '.mjs'
          [path, chunks.fetch("#{Digest::SHA256.hexdigest(path)}#{suffix}")]
        end
        styles.each do |path|
          sheet = compiler.stylesheet(path)
          digest = Digest::SHA256.new.update(path).update("\0").update(sheet)
          name = "/styles/#{digest.hexdigest}.css"
          files[name] = sheet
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
          groups[name] = members.map { File.basename(it) }
        end

        # Publish dependency versions first. An open page can still request its old lazy chunks.
        targets = files.to_h do |name, code|
          target = config.output_path.join(name.delete_prefix('/'))
          unless target.exist?
            target.dirname.mkpath
            File.atomic_write(target) { it.binmode.write(code) }
          end
          [name, target.to_s]
        end
        outputs = names.to_h do |path, name|
          details = { entryPoint: Rails.root.to_s + path }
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
          [targets.fetch(name), details]
        end
        groups.each do |name, members|
          outputs[targets.fetch(name)] = { stylesheets: members }
        end
        File.atomic_write(config.manifest_path) { it.write(JSON.generate(outputs:)) }
      end
    end
  end
end
