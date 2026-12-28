# frozen_string_literal: true

require 'test_helper'
require 'json'

# A CSS module's digest is taken from its identity, in Ruby for the class names a view emits and in
# Go for the class names the stylesheet defines, so the two must agree.
class Proscenium::CssModule::IdentityTest < ActiveSupport::TestCase
  # test/css_module_identity_test.go checks the same rows against Go, so a change on either side
  # fails a test on that side.
  TABLE = JSON.parse(File.read(File.expand_path('../css_module_identities.json', __dir__))).freeze

  describe 'Utils.css_module_identity' do
    TABLE['cases'].each do |row|
      it "matches Go for #{row['path']}" do
        identity = Proscenium::Utils.css_module_identity(row['path'], root: TABLE['root'],
                                                                      gems: TABLE['gems'])

        assert_equal row['identity'], identity
      end
    end
  end

  describe 'Utils.css_module_digest' do
    it 'does not depend on where the app is' do
      path = Rails.root.join('lib/x.module.css')

      assert_equal Digest::SHA1.hexdigest('/lib/x.module.css')[..7],
                   Proscenium::Utils.css_module_digest(path)
    end
  end
end
