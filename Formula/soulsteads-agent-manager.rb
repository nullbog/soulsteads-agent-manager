require "shellwords"

class SoulsteadsAgentManager < Formula
  desc "Manage agent profiles and services across machines from one private console"
  homepage "https://github.com/soulsteads/soulsteads-agent-manager"
  license "Apache-2.0"
  head "ssh://git@github.com/soulsteads/soulsteads-agent-manager.git", branch: "main"

  depends_on "rust" => :build

  def install
    system "cargo", "install", *std_cargo_args
    pkgshare.install "LICENSE", "NOTICE", "README.md", "docs", "assets",
                     "Cargo.toml", "Formula", "install.sh"
  end

  test do
    manager = (bin/"soulsteads-agent-manager").to_s
    assert_match "serve", shell_output(Shellwords.join([manager, "--help"]))
    policy = testpath/"sample node.toml"
    policy.write <<~TOML
      id = "local"
      [[resource]]
      id = "console"
      kind = "manager"
      port = 7810
    TOML
    command = Shellwords.join([manager, "node", policy.to_s])
    result = pipe_output(command, '{"op":"inventory","node":"local"}', 0)
    assert_match '"kind":"manager"', result
    assert_match '"actions":[]', result
    %w[LICENSE NOTICE docs/operations.md docs/recovery.md Cargo.toml Formula/soulsteads-agent-manager.rb install.sh].each do |entry|
      assert_path_exists pkgshare/entry
    end
  end
end
