audio_device = Audio Device
settings = Settings
network_adapter = Network adapter
port = Port
save = Save
connection = Connection
connection_tcp = WIFI / LAN (TCP)
connection_udp = WIFI / LAN (UDP)
connection_usb = USB Serial
connection_adb = USB Adb
connection_quic = QUIC (encrypted)
none = None

tray_show_window = Show Window
tray_connect = Connect
tray_disconnect = Disconnect
tray_stop_listening = Stop Listening
tray_exit = Exit
minimized_to_tray = Application is minimized to system tray

state_disconnected = Disconnected
state_listening = Listening
state_connected = Connected

connect = Connect
listening = Listening...
disconnect = Disconnect
waiting = Waiting...

title_audio_format = Audio format
sample_rate = Sample rate
channel_count = Channel count
audio_format = Audio format
use_recommended_audio_format = Use Recommended Audio Format

title_connection = Connection

denoise = Noise reduction
denoise_enabled = Enabled
denoise_type = Type

voice_activity_detection = Voice Activity Detection (VAD)
voice_activity_detection_enabled = Enabled

gain_control = Gain Control
auto_gain_control = Automatic Gain Control (AGC)

dereverberation = Dereverberation
dereverberation_enabled = Enabled

reset_denoise_settings = Reset Denoise Settings

title_app = App

start_at_login = Start at login
start_minimized = Start minimized
auto_connect = Auto connect
theme = Theme
amplify = Amplify

about = About
about_open = open
repository = Repository
issues_tracker = Report an Issue

export_info = Export info
scan_to_connect = Scan the code to connect on the phone

main_window_title = AndroidMic
settings_window_title = Settings

system_theme = System
dark_theme = Dark
light_theme = Light
hight_contrast_dark_theme = HighContrastDark
hight_contrast_light_theme = HighContrastLight

mono = Mono
stereo = Stereo

clear_logs = Clear logs
target_latency = Jitter buffer

show_stream_metrics = Show connection monitor
metrics_buffer_tooltip =
    Your phone records continuously and sends audio in chunks. The queued audio drops as the computer plays it and rises when a new chunk arrives.
    You can adjust the buffer target in Settings. A higher target handles uneven delivery better and adds playback delay.
    Silence inserted when the buffer ran low since the last refresh.
    Audio processing (such as denoising) and output device latency are not included; to check if a virtual mic adds delay, temporarily switch output to speakers or headphones.
metrics_waiting = Waiting for audio stream...
metrics_buffered_audio = Audio queued
metrics_buffer_target = Buffer target
metrics_auto_added = auto
metrics_packet_gap = App packet arrival gap > { $threshold } ms:
metrics_avg = avg
metrics_longest = max
metrics_lost = Lost packets
metrics_buffer_silence = Silence inserted
metrics_per_sec = /s
