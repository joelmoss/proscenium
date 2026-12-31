# frozen_string_literal: true

# Run from the app with bundle exec ruby, or bin/rails runner to include live Rails aliases.
# This snapshot contains private paths. Keep it outside the checkout and rebuild it after installs.
$LOAD_PATH.unshift File.expand_path('../../../../lib', __dir__) unless defined?(Rails.application)
require 'proscenium/contexts/stale'

map = Proscenium::Contexts::Map
root = map.project_root
abort map::INSTALLING_MESSAGE if map.installing?(root)

problems = Proscenium::Contexts::Stale.problems(root)
abort problems.join("\n") unless problems.empty?

config = Rails.configuration.proscenium if defined?(Rails.application)
external = Array(config&.external)
external |= config.import_map.keys if config.respond_to?(:import_map) && config.import_map
puts JSON.generate(root: defined?(Rails.root) ? Rails.root.to_s : root,
                   project_root: root,
                   gems: Proscenium::BundledGems.paths, contexts: map.contexts(root),
                   aliases: config&.aliases || {}, external:,
                   conditions: [ENV.fetch('RAILS_ENV', 'development')])
