# frozen_string_literal: true

require 'fileutils'

module Flyrail
  # Benchmark only. Writes small stylesheet graphs below app/graph in a temporary Rails root and
  # yields after the initial files and after every edit. Expected styles are the whole current
  # state; expected compiles are those since the last step that did not expect an error.
  class GraphEdits
    RED = 'rgb(255, 0, 0)'
    GREEN = 'rgb(0, 128, 0)'
    BLUE = 'rgb(0, 0, 255)'
    GOLD = 'rgb(255, 215, 0)'
    TEAL = 'rgb(0, 128, 128)'
    NONE = 'rgba(0, 0, 0, 0)'

    # Returns the number of cases yielded.
    def self.run(root, &) = new(root, &).run

    def initialize(root, &block)
      @root = root.to_s
      @block = block
      @count = 0
    end

    def run
      import_edges
      mixin_edges
      nested_mixins
      mixin_names
      import_cascade
      import_cycles
      mixin_cycles
      missing_files
      @count
    end

    private

    def import_edges
      scenario 'imports', :entry
      own = rule(:entry, set(color: RED))
      linked = ->(value) { rule(:entry, set(background_color: value)) }

      pass 'initial, nothing linked',
           { 'entry.module.css' => own, 'one.module.css' => linked[BLUE],
             'two.module.css' => linked[GREEN] },
           [:entry], entry: { color: RED, background_color: NONE }
      pass 'edit a file before it is linked', { 'one.module.css' => linked[GOLD] }, []
      pass 'add an import', { 'entry.module.css' => import('./one.module.css') + own },
           [:entry], entry: { background_color: GOLD }
      pass 'edit the import', { 'one.module.css' => linked[BLUE] },
           [:entry], entry: { background_color: BLUE }
      pass 'redirect the import', { 'entry.module.css' => import('./two.module.css') + own },
           [:entry], entry: { background_color: GREEN }
      pass 'edit the old target', { 'one.module.css' => linked[RED] }, []
      pass 'edit the new target', { 'two.module.css' => linked[TEAL] },
           [:entry], entry: { background_color: TEAL }
      pass 'remove the import', { 'entry.module.css' => own },
           [:entry], entry: { background_color: NONE }
      pass 'edit the removed target', { 'two.module.css' => linked[RED] }, []
      pass 'delete both old targets', { 'one.module.css' => nil, 'two.module.css' => nil }, []
    end

    def mixin_edges
      scenario 'mixins', :a, :b, :plain
      own = set(background_color: GOLD)
      tone = ->(value) { mixin('tone', set(color: value)) }

      pass 'initial, two modules share a mixin',
           { 'a.module.css' => rule(:a, own, call('tone', './shared.css')),
             'b.module.css' => rule(:b, set(color: TEAL), call('tone', './shared.css')),
             'plain.module.css' => rule(:plain, set(color: TEAL)),
             'shared.css' => tone[RED], 'other.css' => tone[GREEN] },
           %i[a b plain],
           a: { color: RED, background_color: GOLD }, b: { color: RED }, plain: { color: TEAL }
      pass 'edit the shared mixin', { 'shared.css' => tone[BLUE] },
           %i[a b], a: { color: BLUE }, b: { color: BLUE }
      pass 'add an unused mixin to the shared file',
           { 'shared.css' => tone[BLUE] + mixin('unused', set(color: RED)) }, []
      pass 'redirect one module',
           { 'b.module.css' => rule(:b, set(color: TEAL), call('tone', './other.css')) },
           [:b], b: { color: GREEN }
      pass 'edit the mixin only one module still uses', { 'shared.css' => tone[RED] },
           [:a], a: { color: RED }
      pass 'edit the redirected mixin', { 'other.css' => tone[GOLD] }, [:b], b: { color: GOLD }
      # The output is unchanged, but the edge is not. The next two steps catch a stale graph.
      pass 'redirect to an identical mixin',
           { 'copy.css' => tone[RED],
             'a.module.css' => rule(:a, own, call('tone', './copy.css')) }, []
      pass 'edit the file left by that redirect', { 'shared.css' => tone[GREEN] }, []
      pass 'edit the identical mixin', { 'copy.css' => tone[BLUE] }, [:a], a: { color: BLUE }
      pass 'remove a mixin call', { 'b.module.css' => rule(:b, set(color: TEAL)) },
           [:b], b: { color: TEAL }
      pass 'edit the uncalled mixin', { 'other.css' => tone[RED] }, []
    end

    def nested_mixins
      scenario 'nested', :a, :b
      base = set(color: TEAL)
      leaf = lambda do |value|
        mixin('inner', call('leaf')) + mixin('leaf', set(color: value))
      end

      pass 'initial, shared chain through a subdirectory',
           { 'a.module.css' => rule(:a, base, call('outer', './lib/outer.css')),
             'b.module.css' => rule(:b, base, call('outer', './lib/outer.css')),
             'lib/outer.css' => mixin('outer', call('inner', '../inner.css')),
             'inner.css' => leaf[RED], 'lib/inner.css' => leaf[GREEN] },
           %i[a b], a: { color: RED }, b: { color: RED }
      pass 'edit the deepest mixin', { 'inner.css' => leaf[BLUE] },
           %i[a b], a: { color: BLUE }, b: { color: BLUE }
      pass 'redirect the nested call',
           { 'lib/outer.css' => mixin('outer', call('inner', './inner.css')) },
           %i[a b], a: { color: GREEN }, b: { color: GREEN }
      pass 'edit the old nested target', { 'inner.css' => leaf[RED] }, []
      pass 'edit the new nested target', { 'lib/inner.css' => leaf[GOLD] },
           %i[a b], a: { color: GOLD }, b: { color: GOLD }
      pass 'remove the nested call',
           { 'lib/outer.css' => mixin('outer', set(background_color: RED)) },
           %i[a b], a: { color: TEAL, background_color: RED },
                    b: { color: TEAL, background_color: RED }
      pass 'edit the removed nested target', { 'lib/inner.css' => leaf[BLUE] }, []
    end

    # Four files each define "shade". Every unqualified call must find the one beside it.
    def mixin_names
      scenario 'names', :entry
      paint = lambda do |property, value|
        mixin('paint', call('shade')) + mixin('shade', set(property => value))
      end
      entry = lambda do |value|
        mixin('shade', set(border_top_color: value)) +
          rule(:entry, call('paint', './left.css'), call('paint', './right.css'), call('shade'))
      end
      panel = lambda do |value|
        mixin('shade', set(border_bottom_color: value)) + rule(:entry, call('shade'))
      end

      pass 'initial, same names in three files',
           { 'entry.module.css' => entry[BLUE], 'left.css' => paint[:color, RED],
             'right.css' => paint[:background_color, GREEN] },
           [:entry], entry: { color: RED, background_color: GREEN, border_top_color: BLUE }
      pass 'edit one of the same-named mixins',
           { 'right.css' => paint[:background_color, GOLD] },
           [:entry], entry: { background_color: GOLD }
      pass 'edit the module\'s own mixin', { 'entry.module.css' => entry[TEAL] },
           [:entry], entry: { border_top_color: TEAL }
      pass 'import a module with its own mixin of that name',
           { 'panel.module.css' => panel[RED],
             'entry.module.css' => import('./panel.module.css') + entry[TEAL] },
           [:entry], entry: { border_bottom_color: RED }
      pass 'edit the imported module\'s mixin', { 'panel.module.css' => panel[GREEN] },
           [:entry], entry: { border_bottom_color: GREEN }
    end

    def import_cascade
      scenario 'cascade', :entry
      own = rule(:entry, set(border_top_color: TEAL))
      first = './first.module.css'
      second = './second.module.css'
      base = ->(value) { rule(:entry, set(color: BLUE, background_color: value)) }
      second_rule = rule(:entry, set(color: GREEN))

      pass 'initial, nested imports in order',
           { 'entry.module.css' => import(first) + import_url(second) + own,
             'first.module.css' => rule(:entry, set(color: RED, background_color: RED,
                                                    border_bottom_color: RED)),
             'second.module.css' => import('./lib/base.module.css') + second_rule,
             'lib/base.module.css' => base[BLUE] },
           [:entry], entry: { color: GREEN, background_color: BLUE, border_bottom_color: RED,
                              border_top_color: TEAL }
      pass 'reorder the imports',
           { 'entry.module.css' => import_url(second) + import(first) + own },
           [:entry], entry: { color: RED, background_color: RED }
      pass 'edit a nested rule that loses the cascade', { 'lib/base.module.css' => base[GOLD] },
           [:entry]
      pass 'repeat an import after another',
           { 'entry.module.css' => import(second) + import(first) + import(second) + own },
           [:entry], entry: { color: GREEN, background_color: GOLD }
      pass 'redirect a nested import to a mixin user',
           { 'tone.css' => mixin('tone', set(background_color: TEAL)),
             'lib/other.module.css' => rule(:entry, call('tone', '../tone.css')),
             'second.module.css' => import('./lib/other.module.css') + second_rule },
           [:entry], entry: { background_color: TEAL }
      pass 'edit the old nested import', { 'lib/base.module.css' => base[RED] }, []
      pass 'edit the mixin behind the nested import',
           { 'tone.css' => mixin('tone', set(background_color: GREEN)) },
           [:entry], entry: { background_color: GREEN }
    end

    def import_cycles
      scenario 'import-cycles', :a, :spare
      own = rule(:a, set(color: RED))
      b = rule(:a, set(background_color: BLUE))
      c = rule(:a, set(border_top_color: GREEN))
      linked = import('./b.module.css') + own
      chained = import('./c.module.css') + b

      pass 'initial, acyclic chain',
           { 'a.module.css' => linked, 'b.module.css' => chained, 'c.module.css' => c,
             'spare.module.css' => rule(:spare, set(color: RED)) },
           %i[a spare], a: { color: RED, background_color: BLUE, border_top_color: GREEN },
                        spare: { color: RED }
      failure 'close a three-file cycle',
              { 'c.module.css' => import('./a.module.css') + c },
              'cycle', 'a.module.css', 'b.module.css', 'c.module.css'
      failure 'edit another module during the error',
              { 'spare.module.css' => rule(:spare, set(color: GOLD)) },
              'cycle', 'a.module.css', 'b.module.css', 'c.module.css'
      # The cycle never published a result, so only the other module's edit is outstanding.
      pass 'restore the chain', { 'c.module.css' => c }, [:spare], spare: { color: GOLD }
      failure 'close a cycle below the entry',
              { 'c.module.css' => import('./b.module.css') + c },
              'cycle', 'b.module.css', 'c.module.css'
      pass 'break it at the other end', { 'b.module.css' => b, 'c.module.css' => c },
           [:a], a: { border_top_color: RED } # No longer set, so it falls back to color.
      failure 'import itself', { 'a.module.css' => import('./a.module.css') + own },
              'cycle', 'a.module.css'
      pass 'recover with different imports',
           { 'a.module.css' => import('./c.module.css') + own },
           [:a], a: { background_color: NONE, border_top_color: GREEN }
    end

    def mixin_cycles
      scenario 'mixin-cycles', :entry
      one = mixin('one', call('two', './two.css'))
      two = mixin('two', set(color: RED))
      leaf = ->(value) { one + mixin('leaf', set(color: value)) }

      pass 'initial, acyclic calls',
           { 'entry.module.css' => rule(:entry, call('one', './one.css')),
             'one.css' => one, 'two.css' => two },
           [:entry], entry: { color: RED }
      failure 'close a cross-file cycle',
              { 'two.css' => mixin('two', call('one', './one.css')) },
              'cycle', 'one.css', 'two.css'
      pass 'restore the calls', { 'two.css' => two }, []
      failure 'call itself', { 'two.css' => mixin('two', call('two')) }, 'cycle', 'two.css'
      # The files refer to each other, but no mixin reaches itself.
      pass 'recover with mutual files and no cycle',
           { 'one.css' => leaf[BLUE], 'two.css' => mixin('two', call('leaf', './one.css')) },
           [:entry], entry: { color: BLUE }
      pass 'edit through the mutual files', { 'one.css' => leaf[GREEN] },
           [:entry], entry: { color: GREEN }
    end

    def missing_files
      scenario 'missing', :entry
      entry = lambda do |name|
        import('./panel.module.css') + rule(:entry, call(name, './tone.css'))
      end
      panel = rule(:entry, set(background_color: BLUE))
      paint = ->(value) { mixin('paint', set(color: value)) }
      wash = ->(value) { mixin('wash', set(color: value)) }

      failure 'initial, import does not exist',
              { 'entry.module.css' => entry['paint'], 'tone.css' => paint[RED] },
              'missing', 'panel.module.css'
      pass 'create the import', { 'panel.module.css' => panel },
           [:entry], entry: { color: RED, background_color: BLUE }
      failure 'delete the import', { 'panel.module.css' => nil }, 'missing', 'panel.module.css'
      pass 'restore the same import', { 'panel.module.css' => panel }, []
      failure 'add a missing nested import',
              { 'panel.module.css' => import('./gone.module.css') + panel },
              'missing', 'gone.module.css'
      pass 'remove the missing nested import', { 'panel.module.css' => panel }, []
      failure 'delete the mixin file', { 'tone.css' => nil }, 'missing', 'tone.css'
      pass 'restore a different mixin', { 'tone.css' => paint[GREEN] },
           [:entry], entry: { color: GREEN }
      failure 'rename the mixin', { 'tone.css' => wash[GREEN] }, 'missing', 'paint', 'tone.css'
      pass 'call the new name with the same result', { 'entry.module.css' => entry['wash'] }, []
      pass 'edit the renamed mixin', { 'tone.css' => wash[GOLD] },
           [:entry], entry: { color: GOLD }
    end

    def scenario(name, *entries)
      @scenario = name
      @entries = entries.map { public_path(it) }.freeze
      @styles = {}
    end

    # Each entry has its own probe. Styles name only the properties this edit changes.
    def pass(label, files, compiled, **styles)
      styles.each do |entry, properties|
        current = @styles[".probe-#{entry}"] ||= {}
        properties.each { |property, value| current[css_name(property)] = value }
      end
      step label, files, { compiled: compiled.map { public_path(it) },
                           styles: @styles.transform_values(&:dup) }
    end

    def failure(label, files, *error)
      step label, files, { error: }
    end

    def step(label, files, expected)
      files.each { |name, source| write(name, source) }
      @count += 1
      @block.call("#{@scenario}: #{label}", @entries, expected)
    end

    # A nil source deletes the file.
    def write(name, source)
      file = File.join(@root, 'app/graph', @scenario, name)
      return File.delete(file) unless source

      FileUtils.mkdir_p(File.dirname(file))
      File.write(file, source)
    end

    def public_path(entry) = "/app/graph/#{@scenario}/#{entry}.module.css"

    def css_name(property) = property.to_s.tr('_', '-')

    def rule(entry, *body) = ":global(.probe-#{entry}) { #{body.join(' ')} }\n"

    def mixin(name, *body) = "@define-mixin #{name} { #{body.join(' ')} }\n"

    def import(path) = "@import '#{path}';\n"

    def import_url(path) = "@import url('#{path}');\n"

    def call(name, file = nil)
      file ? "@mixin #{name} from url('#{file}');" : "@mixin #{name};"
    end

    def set(properties)
      properties.map { |property, value| "#{css_name(property)}: #{value};" }.join(' ')
    end
  end
end
