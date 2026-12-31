# frozen_string_literal: true

# Only for the generated catalog. Keep the same Rails worker and output directory so that each
# compiler can reuse its normal caches. Check the published edits outside the timed intervals.
module Rebuilds
  module_function

  def time(result, phase)
    cpu = Process.times
    start = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    yield
    result["#{phase}_ms"] = (Process.clock_gettime(Process::CLOCK_MONOTONIC) - start) * 1000
    after = Process.times
    result["#{phase}_user_ms"] = (after.utime - cpu.utime) * 1000
    result["#{phase}_sys_ms"] = (after.stime - cpu.stime) * 1000
  end

  def measure
    result = {}
    time(result, :load) do
      # Resolve both bindings without making a native call. Runtime startup on the first
      # call belongs to the first build, not to opening the library.
      if Proscenium.flyrail?
        Proscenium::Flyrail.const_get(:Compiler)
      else
        Proscenium::Builder.const_get(:Request)
      end
    end
    task = Rake::Task['assets:precompile']
    time(result, :first) { task.invoke }
    task.reenable
    time(result, :warm) { task.invoke }
    catalog = Rails.root.join('app/catalog')
    jsx = catalog.join('row0.jsx')
    css = catalog.join('row0.module.css')
    source = jsx.read
    styles = css.read
    begin
      jsx.write(source.sub('Item 0', 'ChangedItem'))
      rebuild(task, result, :jsx, 'ChangedItem')
      css.write(styles.sub('--row: 0', '--row: changedStyle'))
      rebuild(task, result, :css, 'changedStyle')
    ensure
      jsx.write(source)
      css.write(styles)
    end
    result
  end

  def rebuild(task, result, phase, marker)
    config = Proscenium.config
    previous = config.manifest_path.read
    task.reenable
    time(result, phase) { task.invoke }
    raise "Unchanged manifest after #{phase} edit" if previous == config.manifest_path.read

    files = config.output_path.glob('**/*.{js,mjs,css}')
    raise "Missing #{phase} edit" unless files.any? { it.read.include?(marker) }
  end
end
