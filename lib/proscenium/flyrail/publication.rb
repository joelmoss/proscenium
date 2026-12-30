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
        names = scripts.to_h do |path|
          suffix = path.end_with?('.jsx') ? '.jsx.mjs' : '.mjs'
          name = "./#{Digest::SHA256.hexdigest(path)}#{suffix}"
          files.fetch(name)
          [path, name]
        end
        styles.each do |path|
          name = "./#{Digest::SHA256.hexdigest(path)}.css"
          files[name] = compiler.stylesheet(path)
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

          name = "./#{Digest::SHA256.hexdigest(members.join)}.css"
          files[name] = sheets.join("\n")
          groups[name] = members.map { File.basename(it) }
        end

        # One version for the whole graph keeps relative imports valid through cycles and lets
        # previously loaded pages request lazy modules from the same build.
        digest = Digest::SHA256.new
        files.each { |name, code| digest << name << code.bytesize.to_s << ':' << code }
        directory = config.output_path.join(digest.hexdigest)
        directory.mkpath
        files.each do |name, code|
          target = directory.join(File.basename(name))
          File.atomic_write(target) { it.binmode.write(code) } unless target.exist?
        end
        outputs = names.to_h do |path, name|
          [directory.join(File.basename(name)).to_s, { entryPoint: Rails.root.to_s + path }]
        end
        groups.each do |name, members|
          outputs[directory.join(File.basename(name)).to_s] = { stylesheets: members }
        end
        File.atomic_write(config.manifest_path) { it.write(JSON.generate(outputs:)) }
      end
    end
  end
end
