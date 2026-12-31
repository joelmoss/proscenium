# frozen_string_literal: true

require_relative '../error'
require_relative '../flyrail'

module Proscenium
  module CLI
    module Check
      module_function

      def call(args, reporter)
        if args.size < 2 || args.any? { it.start_with?('-') }
          raise Error.new('PSM-E-USAGE', detail: 'Expected check CONFIG ENTRY...')
        end

        config, *entries = args
        report = Flyrail::Compiler.new(File.expand_path(config)).check(entries)
        if reporter.json?
          reporter.document(report)
        else
          reporter.result(summary(report), event: 'check')
        end
        report.fetch('failures').empty? ? 0 : 1
      rescue Proscenium::Error => e
        raise Error.new('PSM-E-USAGE', detail: "Flyrail check failed: #{e.message}")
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
