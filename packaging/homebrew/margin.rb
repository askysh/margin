# Homebrew cask for Margin.app. scripts/homebrew-render.sh fills in the version
# and the DMG's sha256; .github/workflows/homebrew-tap.yml puts the result in
# Casks/margin.rb of github.com/askysh/homebrew-tap once a release is published.
cask "margin" do
  version "@VERSION@"
  sha256 "@SHA256@"

  url "https://github.com/askysh/margin/releases/download/v#{version}/Margin-#{version}.dmg"
  name "Margin"
  desc "Meeting notepad with local transcription and speaker names"
  homepage "https://github.com/askysh/margin"

  livecheck do
    url :url
    strategy :github_latest
  end

  auto_updates true
  depends_on arch: :arm64
  depends_on macos: :sonoma

  app "Margin.app"

  uninstall launchctl: "com.akashmishra.margin.login",
            quit:      "com.akashmishra.margin"

  # Not the whole Margin folder: `audio` in it holds the recordings of "Keep audio on this Mac".
  zap trash: [
    "~/Library/Application Support/Margin/calendars.json",
    "~/Library/Application Support/Margin/config.toml",
    "~/Library/Application Support/Margin/drafts",
    "~/Library/Application Support/Margin/folders.json",
    "~/Library/Application Support/Margin/locks",
    "~/Library/Application Support/Margin/mcp-dead",
    "~/Library/Application Support/Margin/mcp-reads",
    "~/Library/Application Support/Margin/prefs.json",
    "~/Library/Application Support/Margin/state",
    "~/Library/Caches/com.akashmishra.margin",
    "~/Library/LaunchAgents/com.akashmishra.margin.login.plist",
    "~/Library/Preferences/com.akashmishra.margin.plist",
    "~/Library/Saved Application State/com.akashmishra.margin.savedState",
    "~/Library/WebKit/com.akashmishra.margin",
  ]

  caveats <<~EOS
    Margin updates itself. It needs macOS 14.4 or later for call recording.
    Your meetings stay in the folder you chose, also after `brew uninstall --zap`. So does
    audio kept on this Mac, in ~/Library/Application Support/Margin/audio.
  EOS
end
