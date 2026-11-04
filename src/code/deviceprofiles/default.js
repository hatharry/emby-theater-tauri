define(
  [
    "modules/htmlvideoplayer/basehtmlplayer.js",
    "modules/htmlvideoplayer/plugin.js",
  ],
  function (baseMod, playerMod) {
    // Static device profile for the desktop (amd64) native app. The
    // DirectPlayProfiles below were derived EMPIRICALLY: every container x
    // codec combination the client's own browserdeviceprofile builder can
    // emit was generated with ffmpeg and played through this exact media
    // engine (WebKitGTK 2.52 + GStreamer, the same stack the Tauri binary
    // embeds) at both 320x240 and 1280x720. A combination is listed as
    // direct-playable only if <video> reached 'ended' at >= ~1x real time
    // with no MediaError. canPlayType was NOT used (it returns "maybe" for
    // formats GStreamer cannot actually decode).
    //
    // Findings that shaped this profile:
    // - The desktop decodes H.264/HEVC/AV1/VP8/VP9/MPEG-4/MPEG-2 in software
    //   at real time, so all of them direct-play (unlike the Pi, which has no
    //   HEVC/AV1 block and must transcode those).
    // - Native HLS via <video src=m3u8> FAILS (MediaError 4): GStreamer's
    //   hlsdemux advertises no URI-handling capability, so WebKit's playbin
    //   path cannot open a playlist. But the client does NOT use that path —
    //   setCurrentSrc routes any .m3u8 through hls.js + MSE (MediaSource is
    //   present, so enableHlsJsPlayer() is true), and hls.js plays the
    //   server's HLS with the FULL seekable range (verified: dur=6168,
    //   seekable 0-6168, no errors). So the first video TranscodingProfile is
    //   HLS/ts, which gives reliable seeking (the progressive mkv/http path
    //   suffers the WebKitGTK index-less seek clamp on some MKVs).
    // - AC3/E-AC3: the old note here said they direct-play only in Matroska
    //   because ffmpeg cannot MUX them into MP4 — but that is a constraint on
    //   the server's transcode OUTPUT, not on demuxing. This engine DEMUXES
    //   ac3/eac3 from mp4/mov/ts fine (qtdemux src pads are ANY; verified:
    //   gst-discoverer reports "E-AC-3 (ATSC A/52B)" in mp4 and mov, and
    //   playbin3 reaches PLAYING with 0 errors, decoding via ac3parse +
    //   avdec_eac3/libav). So eac3 is listed for mp4,m4v / mov / ts and
    //   HEVC+E-AC3 mp4s direct-play instead of transcoding to h264+aac.
    // - One entry per container: each lists the UNION of the video and audio
    //   codecs that passed for that container. HEVC and AV1 direct-play here
    //   (software decode) — unlike the Pi profile, which omits them so the
    //   server transcodes to H.264.
    // - DTS (dca) decodes in real time via GStreamer's dtsdec/avdec_dca, so it
    //   direct-plays in every container that carries it (verified by playback).
    var PROFILE = {
  MaxStaticBitrate: 200000000,
  MaxStreamingBitrate: 200000000,
  MusicStreamingTranscodingBitrate: 192000,
  DirectPlayProfiles: [
    {
      Container: "mp4,m4v",
      Type: "Video",
      VideoCodec: "h264,hevc,mpeg2video,mpeg4",
      AudioCodec: "aac,ac3,eac3,alac,flac,mp3,dts"
    },
    {
      Container: "mkv",
      Type: "Video",
      VideoCodec: "h264,hevc,av1,vp8,vp9,mpeg2video,mpeg4",
      AudioCodec: "aac,ac3,eac3,flac,mp3,opus,pcm_s16le,vorbis,dts"
    },
    {
      Container: "webm",
      Type: "Video",
      VideoCodec: "vp8,vp9,av1",
      AudioCodec: "opus,vorbis"
    },
    {
      Container: "ts",
      Type: "Video",
      VideoCodec: "h264,hevc,mpeg2video",
      AudioCodec: "aac,ac3,eac3,mp3,dts"
    },
    {
      Container: "mov",
      Type: "Video",
      VideoCodec: "h264,hevc,mpeg4",
      AudioCodec: "aac,eac3,alac,pcm_s16le,dts"
    },
    {
      Container: "flv",
      Type: "Video",
      VideoCodec: "h264",
      AudioCodec: "aac,mp3"
    },
    {
      Container: "avi",
      Type: "Video",
      VideoCodec: "h264,mpeg2video,mpeg4",
      AudioCodec: "mp3,pcm_s16le"
    },
    {
      Container: "3gp",
      Type: "Video",
      VideoCodec: "h264,mpeg4",
      AudioCodec: "aac"
    },
    {
      Container: "mp3",
      Type: "Audio",
      AudioCodec: "mp3"
    },
    {
      Container: "aac",
      Type: "Audio",
      AudioCodec: "aac"
    },
    {
      Container: "m4a",
      Type: "Audio",
      AudioCodec: "aac,alac"
    },
    {
      Container: "opus",
      Type: "Audio",
      AudioCodec: "opus"
    },
    {
      Container: "webma,webm",
      Type: "Audio",
      AudioCodec: "opus,vorbis"
    },
    {
      Container: "ogg",
      Type: "Audio",
      AudioCodec: "vorbis"
    },
    {
      Container: "flac",
      Type: "Audio",
      AudioCodec: "flac"
    },
    {
      Container: "wav",
      Type: "Audio",
      AudioCodec: "pcm_s16le,pcm_s24le"
    },
    {
      Container: "mp4",
      Type: "Audio",
      AudioCodec: "aac,alac"
    },
    {
      Container: "dts",
      Type: "Audio",
      AudioCodec: "dts"
    }
  ],
  TranscodingProfiles: [
    {
      // VideoCodec includes hevc so an HEVC source that must be remuxed for
      // other reasons (bitrate, burn-in subs, audio) can keep its video
      // stream via copy instead of being downgraded to h264 - this engine
      // software-decodes hevc in real time (see DirectPlayProfiles note).
      Container: "ts",
      Type: "Video",
      VideoCodec: "h264,hevc",
      AudioCodec: "aac,mp3,ac3",
      Protocol: "hls",
      Context: "Streaming",
      MaxAudioChannels: "6",
      MinSegments: "2",
      BreakOnNonKeyFrames: true
    },
    {
      Container: "aac",
      Type: "Audio",
      AudioCodec: "aac",
      Context: "Streaming",
      Protocol: "http",
      MaxAudioChannels: "2"
    },
    {
      Container: "mp3",
      Type: "Audio",
      AudioCodec: "mp3",
      Context: "Streaming",
      Protocol: "http",
      MaxAudioChannels: "2"
    },
    {
      Container: "opus",
      Type: "Audio",
      AudioCodec: "opus",
      Context: "Streaming",
      Protocol: "http",
      MaxAudioChannels: "2"
    },
    {
      Container: "wav",
      Type: "Audio",
      AudioCodec: "wav",
      Context: "Streaming",
      Protocol: "http",
      MaxAudioChannels: "2"
    }
  ],
  ContainerProfiles: [],
  CodecProfiles: [
    {
      Type: "Video",
      Codec: "h264",
      Conditions: [
        {
          Condition: "EqualsAny",
          Property: "VideoProfile",
          Value: "high|main|baseline|constrained baseline|high 10",
          IsRequired: false
        },
        {
          Condition: "LessThanEqual",
          Property: "VideoLevel",
          Value: "62",
          IsRequired: false
        }
      ]
    },
    {
      Type: "Video",
      Codec: "hevc",
      Conditions: [
        {
          Condition: "EqualsAny",
          Property: "VideoProfile",
          Value: "main|main 10|main still picture",
          IsRequired: false
        }
      ]
    },
    {
      Type: "VideoAudio",
      Codec: "ac3",
      Conditions: [
        {
          Condition: "LessThanEqual",
          Property: "AudioChannels",
          Value: "6",
          IsRequired: false
        }
      ]
    },
    {
      Type: "VideoAudio",
      Codec: "eac3",
      Conditions: [
        {
          Condition: "LessThanEqual",
          Property: "AudioChannels",
          Value: "16",
          IsRequired: false
        }
      ]
    }
  ],
  // Subtitle handling verified empirically against this engine (WebKitGTK
  // 2.52 + GStreamer) by muxing/generating each format and playing it, and
  // cross-checked against the client's own browserdeviceprofile builder:
  // - Embedded text tracks (mov_text in mp4; subrip/ass/ssa in mkv) are
  //   exposed on video.textTracks and rendered by the client's own path, so
  //   direct-play carries them with no profile entry needed. webvtt muxed
  //   into mkv is NOT exposed by GStreamer, but that is rare in practice.
  // - For EXTERNAL subs the client does not use native <track>: it fetches
  //   the DeliveryUrl and parses it itself. vtt goes through its bundled
  //   webvtt parser (modules/webvtt/vtt.js), which REQUIRES a WEBVTT
  //   signature, and ass/ssa go through SubtitlesOctopus (a canvas renderer
  //   loaded when window.Worker + canvas 2d exist, both true here). Feeding
  //   raw srt/subviewer/microdvd to <track> or to the strict parser fails,
  //   so we advertise ONLY vtt/ass/ssa External. The server then converts
  //   any other subtitle to vtt for us.
  // - MediaSource is present in this webview, so the client's
  //   enableHlsJsPlayer() returns true and its builder also emits the HLS
  //   subtitle set (vtt/Hls + eia_608/708 VideoSideData). We mirror that so
  //   embedded/HLS-delivered captions match what the builder would have
  //   produced. This whole set is identical to the Pi profile's subtitles.
  SubtitleProfiles: [
    {
      Format: "vtt",
      Method: "Hls"
    },
    {
      Format: "eia_608",
      Method: "VideoSideData",
      Protocol: "hls"
    },
    {
      Format: "eia_708",
      Method: "VideoSideData",
      Protocol: "hls"
    },
    {
      Format: "vtt",
      Method: "External",
      AllowChunkedResponse: true
    },
    {
      Format: "ass",
      Method: "External",
      AllowChunkedResponse: true
    },
    {
      Format: "ssa",
      Method: "External",
      AllowChunkedResponse: true
    }
  ],
  ResponseProfiles: [
    {
      Type: "Video",
      Container: "m4v",
      MimeType: "video/mp4"
    }
  ]
};

    function fresh() {
      // New copy per call: the client mutates the returned profile (e.g.
      // playbackmanager clears DirectPlayProfiles for live TV).
      return Promise.resolve(JSON.parse(JSON.stringify(PROFILE)));
    }

    // The concrete player (HtmlVideoPlayer) copies BaseHtmlPlayer.prototype
    // onto its own prototype via Object.assign at load time, so patch the
    // player class prototype (what instances resolve through) and the base
    // prototype too, in case the hierarchy differs across client versions.
    var base = baseMod && baseMod.default ? baseMod.default : baseMod;
    var player = playerMod && playerMod.default ? playerMod.default : playerMod;
    if (base && base.prototype) base.prototype.getDeviceProfile = fresh;
    if (player && player.prototype) player.prototype.getDeviceProfile = fresh;

    return function () {
      this.id = "defaultdeviceprofile";
      this.name = "Desktop Device Profile";
      this.type = "defaultdeviceprofile";
    };
  }
);
