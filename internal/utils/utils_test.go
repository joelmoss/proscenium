package utils

import "testing"

// A bare "." and ".." name the importing directory's index and its parent's, so they are relative
// paths, not package names (PROS-106). Anything else beginning with a dot keeps the meaning it had.
func TestPathIsRelativeAndIsBareModule(t *testing.T) {
	cases := []struct {
		name     string
		relative bool
		bare     bool
	}{
		{".", true, false},
		{"..", true, false},
		{"./x", true, false},
		{"../x", true, false},
		{"...", false, true},
		{".foo", false, true},
		{"lodash", false, true},
	}

	for _, c := range cases {
		if got := PathIsRelative(c.name); got != c.relative {
			t.Errorf("PathIsRelative(%q) = %v, want %v", c.name, got, c.relative)
		}
		if got := IsBareModule(c.name); got != c.bare {
			t.Errorf("IsBareModule(%q) = %v, want %v", c.name, got, c.bare)
		}
	}
}

// path.Ext reads "." as the extension of a bare "." or ".."; both name directories.
func TestHasExtension(t *testing.T) {
	cases := map[string]bool{
		".":          false,
		"..":         false,
		"":           false,
		"./x":        false,
		"./x.js":     true,
		"../x.js":    true,
		"lodash":     false,
		"pkg/one.js": true,
		".gitignore": true,
		"/lib/a.b/c": false,
	}

	for name, want := range cases {
		if _, got := HasExtension(name); got != want {
			t.Errorf("HasExtension(%q) = %v, want %v", name, got, want)
		}
	}
}
