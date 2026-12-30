# frozen_string_literal: true

require 'open3'

module Proscenium
  module CLI
    # Flyrail is a separate trial executable, not the engine's shared library.
    module Check
      module_function

      def call(args, reporter)
        if args.size < 2 || args.any? { it.start_with?('-') }
          raise Error.new('PSM-E-USAGE', detail: 'Expected check CONFIG ENTRY...')
        end

        binary = ENV.fetch('FLYRAIL_BIN', 'flyrail-js')
        output, error, status = Open3.capture3(binary, 'check', *args)
        unless [0, 1].include?(status.exitstatus) && !output.empty?
          raise Error.new('PSM-E-USAGE', detail: "Flyrail check failed: #{error.strip}")
        end

        report = JSON.parse(output)
        if reporter.json?
          reporter.document(report)
        else
          reporter.result(summary(report), event: 'check')
        end
        status.exitstatus
      rescue Errno::ENOENT, Errno::EACCES
        detail = 'Set FLYRAIL_BIN to the Rails-enabled flyrail-js executable.'
        raise Error.new('PSM-E-USAGE', detail:)
      end

      def summary(report)
        failures = report.fetch('failures')
        lines = ["#{Reporter.count(report.fetch('modules'), 'module')} checked, " \
                 "#{Reporter.count(failures.size, 'problem')}"]
        failures.each do |failure|
          chain = failure.fetch('chain')
          lines << '' << (failure['package'] || chain.last) << "  #{failure.fetch('message')}"
          lines << "  via #{chain.join(' -> ')}"
        end
        lines.join("\n")
      end
    end
  end
end
