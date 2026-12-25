# Windows only: speaks s0.txt, s1.txt and so on in <folder> to 16 kHz mono WAV files beside
# them, for make-fixtures.sh. The even lines are Zira and the odd lines are David. Both
# voices come with Windows. Nothing plays: the speech goes to the files.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Speech
$format = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(16000, [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen, [System.Speech.AudioFormat.AudioChannel]::Mono)
$voices = 'Microsoft Zira Desktop', 'Microsoft David Desktop'
$synth = New-Object System.Speech.Synthesis.SpeechSynthesizer
try {
  for ($i = 0; Test-Path "$Folder\s$i.txt"; $i++) {
    $synth.SelectVoice($voices[$i % 2])
    $synth.SetOutputToWaveFile("$Folder\s$i.wav", $format)
    $synth.Speak([IO.File]::ReadAllText("$Folder\s$i.txt"))
    $synth.SetOutputToNull()
  }
} finally {
  $synth.Dispose()
}
