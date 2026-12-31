# frozen_string_literal: true

module Proscenium
  module Flyrail
    # Check the app's settings at boot without opening the library in a prefork master.
    module Settings
      module_function

      def validate!(config)
        errors = []
        unless config.bundle == true
          errors << 'remove bundle: Flyrail groups production modules automatically'
        end
        unless config.code_splitting == true
          errors << 'remove code_splitting: dynamic imports always load on demand'
        end
        errors << 'remove debug: Flyrail does not expose esbuild tracing' if config.debug
        unless config.esbuild_source_maps == 'linked'
          errors << 'replace esbuild_source_maps with flyrail_source_maps (true or false)'
        end
        unless [true, false].include?(config.flyrail_source_maps)
          errors << 'set flyrail_source_maps to true or false'
        end
        unless config.external.respond_to?(:all?) &&
               config.external.all? { it.is_a?(String) && it.present? && it.count('*') <= 1 }
          errors << 'use nonempty strings with at most one wildcard per external pattern'
        end
        unless config.aliases.is_a?(Hash) && config.aliases.all? { |k, v| valid_alias?(k, v) }
          errors << 'set aliases to a hash of names and nonempty string targets'
        end
        return if errors.empty?

        raise ArgumentError, "Invalid config.proscenium for Flyrail: #{errors.join('; ')}"
      end

      def valid_alias?(name, target)
        (name.is_a?(Symbol) || name.is_a?(String)) && name.to_s.present? &&
          target.is_a?(String) && target.present?
      end
    end
  end
end
