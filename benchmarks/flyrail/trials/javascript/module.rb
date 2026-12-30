# frozen_string_literal: true

require 'proscenium/flyrail/compiler'

directory = File.expand_path('../../../../tmp/flyrail-js/release', __dir__)
Proscenium::Flyrail::Compiler.load_library(File.join(directory, FFI.map_library_name('flyrail_js')))
