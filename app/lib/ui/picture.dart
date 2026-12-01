import 'dart:ui' as ui;

import 'package:flutter/material.dart';
import 'package:irondash_engine_context/irondash_engine_context.dart';

import '../src/rust/api/viewer.dart';

/// A decoded picture ready to draw: a Flutter texture filled by Rust (the
/// pixels never reach Dart) or, where textures are not available, a
/// [ui.Image] made from pixels Rust handed over.
abstract class Pic {
  int get width;
  int get height;
  Widget build({Key? key, BoxFit fit = BoxFit.contain});
  void dispose();
}

class _TexturePic implements Pic {
  _TexturePic(this.id, this.width, this.height);
  final int id;
  @override
  final int width;
  @override
  final int height;
  bool _gone = false;

  @override
  Widget build({Key? key, BoxFit fit = BoxFit.contain}) => FittedBox(
    key: key,
    fit: fit,
    child: SizedBox(
      width: width.toDouble(),
      height: height.toDouble(),
      child: Texture(textureId: id, filterQuality: FilterQuality.medium),
    ),
  );

  @override
  void dispose() {
    if (_gone) return;
    _gone = true;
    releaseTexture(textureId: id);
  }
}

class _ImagePic implements Pic {
  _ImagePic(this.image);
  final ui.Image image;
  @override
  int get width => image.width;
  @override
  int get height => image.height;

  @override
  Widget build({Key? key, BoxFit fit = BoxFit.contain}) => RawImage(
    key: key,
    image: image,
    fit: fit,
    filterQuality: FilterQuality.medium,
  );

  @override
  void dispose() => image.dispose();
}

/// Turns pixels Rust decoded into a GPU image, then zeroes the Dart copy.
Future<ui.Image> pictureToImage(RenderedPicture p) async {
  final buf = await ui.ImmutableBuffer.fromUint8List(p.rgba);
  final desc = ui.ImageDescriptor.raw(
    buf,
    width: p.width,
    height: p.height,
    pixelFormat: ui.PixelFormat.rgba8888,
  );
  try {
    final codec = await desc.instantiateCodec();
    final frame = await codec.getNextFrame();
    codec.dispose();
    return frame.image;
  } finally {
    desc.dispose();
    buf.dispose();
    p.rgba.fillRange(0, p.rgba.length, 0);
  }
}

/// False once textures failed here; then pictures go through Dart.
bool texturesWork = true;

Future<int>? _engine;

/// Draws [request] from [viewer]: into a texture when the platform allows,
/// otherwise through a [ui.Image].
Future<Pic> showPicture(FileViewer viewer, PictureRequest request) async {
  if (texturesWork) {
    try {
      final engine = await (_engine ??= EngineContext.instance
          .getEngineHandle());
      final s = await viewer.showPicture(
        engineHandle: engine,
        request: request,
      );
      return _TexturePic(s.textureId, s.width, s.height);
    } catch (_) {
      // Draw it through Dart instead. If that works, textures are what
      // failed: stop trying them. If it fails too, its error is shown.
      final pic = await _throughDart(viewer, request);
      texturesWork = false;
      return pic;
    }
  }
  return _throughDart(viewer, request);
}

Future<Pic> _throughDart(FileViewer viewer, PictureRequest request) async {
  final p = await switch (request) {
    PictureRequest_Image(:final maxWidth, :final maxHeight) =>
      viewer.renderImage(maxWidth: maxWidth, maxHeight: maxHeight),
    PictureRequest_Frame(:final index, :final maxWidth, :final maxHeight) =>
      viewer.renderFrame(
        index: index,
        maxWidth: maxWidth,
        maxHeight: maxHeight,
      ),
    PictureRequest_Page(:final index, :final maxWidth, :final maxHeight) =>
      viewer.renderPage(index: index, maxWidth: maxWidth, maxHeight: maxHeight),
    PictureRequest_Edited(:final edits, :final maxWidth, :final maxHeight) =>
      viewer.renderEdited(
        edits: edits,
        maxWidth: maxWidth,
        maxHeight: maxHeight,
      ),
  };
  return _ImagePic(await pictureToImage(p));
}
