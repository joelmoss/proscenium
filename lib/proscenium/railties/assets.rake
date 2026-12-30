# frozen_string_literal: true

namespace :assets do
  desc 'Compile Proscenium assets'
  task precompile: :environment do
    puts "\nPre-compiling assets..."

    # Raises Proscenium::Builder::CompileError, with esbuild's messages, when the build fails.
    if Proscenium.config.flyrail_library
      Proscenium::Flyrail::Publication.write
    else
      Proscenium::Builder.compile
    end

    puts "\nAssets pre-compiled successfully."

    if Rails.env.development?
      puts "\nWarning: You are precompiling assets in development. Rails will not " \
           'serve any changed assets until you delete ' \
           "public#{Rails.application.config.proscenium.output_dir}/.manifest.json"
    end
  end
end
