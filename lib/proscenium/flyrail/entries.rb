# frozen_string_literal: true

module Proscenium
  module Flyrail
    # Virtual gem URLs need not have a physical node_modules directory in the app.
    module Entries
      module_function

      def expand(pattern)
        pattern = pattern.to_s.delete_prefix('./').delete_prefix('/')
        match = %r{\A(?:node_modules/)?@rubygems/([^/]+)/(.+)\z}.match(pattern)
        return Dir.glob(pattern, base: Rails.root).map { "/#{it}" } unless match

        name, glob = match.captures
        raise Error, "Invalid gem entry: #{pattern}" if glob.split('/').include?('..')

        BundledGems.paths.flat_map do |gem, root|
          next [] unless File.fnmatch?(name, gem, File::FNM_EXTGLOB)

          Dir.glob(glob, base: root).map { "/node_modules/@rubygems/#{gem}/#{it}" }
        end
      end
    end
  end
end
