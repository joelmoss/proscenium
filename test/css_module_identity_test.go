package proscenium_test

import (
	"encoding/json"
	b "joelmoss/proscenium/internal/builder"
	"joelmoss/proscenium/internal/types"
	"joelmoss/proscenium/internal/utils"
	"os"
	"path/filepath"
	"regexp"

	. "github.com/onsi/ginkgo/v2"
	. "github.com/onsi/gomega"
)

// What follows the name in a CSS module class name: its digest, and its readable suffix if it has one.
var classNameEnding = regexp.MustCompile(`_[0-9a-f]{8}[\w-]*`)

// Builds an app and a gem written to the given directories, under a new temporary one each time.
func buildFrom(appDir string, gemDir string, entryPoint string) string {
	base, err := filepath.EvalSymlinks(GinkgoT().TempDir())
	Expect(err).NotTo(HaveOccurred())

	app := filepath.ToSlash(filepath.Join(base, appDir))
	gem := filepath.ToSlash(filepath.Join(base, gemDir))
	for path, contents := range map[string]string{
		app + "/lib/x.module.css": ".x { color: red; }",
		app + "/lib/x.js":         "import s from './x.module.css'; console.log(s.x)",
		gem + "/y.module.css":     ".y { color: blue; }",
		gem + "/y.js":             "import s from './y.module.css'; console.log(s.y)",
	} {
		Expect(os.MkdirAll(filepath.Dir(path), 0o755)).To(Succeed())
		Expect(os.WriteFile(path, []byte(contents), 0o644)).To(Succeed())
	}

	cfg := newTestConfig()
	cfg.RootPath = app
	cfg.RubyGems = map[string]string{"gem1": gem}

	success, code, _ := b.BuildToString(entryPoint, cfg)
	Expect(success).To(BeTrue(), code)

	return code
}

var _ = Describe("CSS module class names", func() {
	for _, entryPoint := range []string{
		"lib/x.module.css",
		"lib/x.js",
		"node_modules/@rubygems/gem1/y.module.css",
		"node_modules/@rubygems/gem1/y.js",
	} {
		for _, env := range []types.Environment{types.TestEnv, types.ProdEnv} {
			It("do not depend on where "+entryPoint+" is on disk, in "+env.String(), func() {
				names := func(appDir string, gemDir string) []string {
					code := buildFrom(appDir, gemDir, entryPoint)
					found := classNameEnding.FindAllString(code, -1)
					Expect(found).NotTo(BeEmpty(), code)

					return found
				}

				original := names("app", "gems/gem1")

				Expect(names("releases/2/app", "gems/gem1")).To(Equal(original))
				Expect(names("app", "app/vendor/bundle/gem1")).To(Equal(original))
			})
		}
	}
})

// The table test/css_module/identity_test.rb checks Proscenium::Utils.css_module_identity against.
type cssModuleIdentities struct {
	Root  string            `json:"root"`
	Gems  map[string]string `json:"gems"`
	Cases []struct {
		Path     string `json:"path"`
		Identity string `json:"identity"`
	} `json:"cases"`
}

var _ = Describe("CssModuleIdentity", func() {
	data, err := os.ReadFile("css_module_identities.json")
	if err != nil {
		panic(err)
	}

	var table cssModuleIdentities
	if err := json.Unmarshal(data, &table); err != nil {
		panic(err)
	}

	for _, row := range table.Cases {
		It("gives "+row.Identity+" for "+row.Path+", as Ruby does", func() {
			cfg := newTestConfig()
			cfg.RootPath = table.Root
			cfg.RubyGems = table.Gems

			Expect(utils.CssModuleIdentity(cfg)(row.Path)).To(Equal(row.Identity))
		})
	}
})
