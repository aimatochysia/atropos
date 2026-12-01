// GENERATED CODE - DO NOT MODIFY BY HAND
// coverage:ignore-file
// ignore_for_file: type=lint, type=warning, deprecated_member_use, deprecated_member_use_from_same_package
// ignore_for_file: unused_element, deprecated_member_use, deprecated_member_use_from_same_package, use_function_type_syntax_for_parameters, unnecessary_const, avoid_init_to_null, invalid_override_different_default_values_named, prefer_expression_function_bodies, annotate_overrides, invalid_annotation_target, unnecessary_question_mark

part of 'fido.dart';

// **************************************************************************
// FreezedGenerator
// **************************************************************************

// GENERATED CODE - DO NOT MODIFY BY HAND
// dart format off
T _$identity<T>(T value) => value;
/// @nodoc
mixin _$FidoVia {





@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is FidoVia);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
    return 'FidoVia()';
}


}

/// @nodoc
class $FidoViaCopyWith<$Res>  {
$FidoViaCopyWith(FidoVia _, $Res Function(FidoVia) __);
}


/// Adds pattern-matching-related methods to [FidoVia].
extension FidoViaPatterns on FidoVia {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( FidoVia_Nfc value)?  nfc,TResult Function( FidoVia_UsbReports value)?  usbReports,TResult Function( FidoVia_Usb value)?  usb,TResult Function( FidoVia_Windows value)?  windows,required TResult orElse(),}){
final _that = this;
switch (_that) {
case FidoVia_Nfc() when nfc != null:
return nfc(_that);case FidoVia_UsbReports() when usbReports != null:
return usbReports(_that);case FidoVia_Usb() when usb != null:
return usb(_that);case FidoVia_Windows() when windows != null:
return windows(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( FidoVia_Nfc value)  nfc,required TResult Function( FidoVia_UsbReports value)  usbReports,required TResult Function( FidoVia_Usb value)  usb,required TResult Function( FidoVia_Windows value)  windows,}){
final _that = this;
switch (_that) {
case FidoVia_Nfc():
return nfc(_that);case FidoVia_UsbReports():
return usbReports(_that);case FidoVia_Usb():
return usb(_that);case FidoVia_Windows():
return windows(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( FidoVia_Nfc value)?  nfc,TResult? Function( FidoVia_UsbReports value)?  usbReports,TResult? Function( FidoVia_Usb value)?  usb,TResult? Function( FidoVia_Windows value)?  windows,}){
final _that = this;
switch (_that) {
case FidoVia_Nfc() when nfc != null:
return nfc(_that);case FidoVia_UsbReports() when usbReports != null:
return usbReports(_that);case FidoVia_Usb() when usb != null:
return usb(_that);case FidoVia_Windows() when windows != null:
return windows(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function()?  nfc,TResult Function()?  usbReports,TResult Function( String path)?  usb,TResult Function()?  windows,required TResult orElse(),}) {final _that = this;
switch (_that) {
case FidoVia_Nfc() when nfc != null:
return nfc();case FidoVia_UsbReports() when usbReports != null:
return usbReports();case FidoVia_Usb() when usb != null:
return usb(_that.path);case FidoVia_Windows() when windows != null:
return windows();case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function()  nfc,required TResult Function()  usbReports,required TResult Function( String path)  usb,required TResult Function()  windows,}) {final _that = this;
switch (_that) {
case FidoVia_Nfc():
return nfc();case FidoVia_UsbReports():
return usbReports();case FidoVia_Usb():
return usb(_that.path);case FidoVia_Windows():
return windows();}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function()?  nfc,TResult? Function()?  usbReports,TResult? Function( String path)?  usb,TResult? Function()?  windows,}) {final _that = this;
switch (_that) {
case FidoVia_Nfc() when nfc != null:
return nfc();case FidoVia_UsbReports() when usbReports != null:
return usbReports();case FidoVia_Usb() when usb != null:
return usb(_that.path);case FidoVia_Windows() when windows != null:
return windows();case _:
  return null;

}
}

}

/// @nodoc


class FidoVia_Nfc extends FidoVia {
  const FidoVia_Nfc(): super._();
  






@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is FidoVia_Nfc);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
    return 'FidoVia.nfc()';
}


}




/// @nodoc


class FidoVia_UsbReports extends FidoVia {
  const FidoVia_UsbReports(): super._();
  






@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is FidoVia_UsbReports);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
    return 'FidoVia.usbReports()';
}


}




/// @nodoc


class FidoVia_Usb extends FidoVia {
  const FidoVia_Usb({required this.path}): super._();
  

 final  String path;

/// Create a copy of FidoVia
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$FidoVia_UsbCopyWith<FidoVia_Usb> get copyWith => _$FidoVia_UsbCopyWithImpl<FidoVia_Usb>(this, _$identity);



@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is FidoVia_Usb&&(identical(other.path, path) || other.path == path));
}


@override
int get hashCode {
    return Object.hash(runtimeType,path);
}

@override
String toString() {
    return 'FidoVia.usb(path: $path)';
}


}

/// @nodoc
abstract mixin class $FidoVia_UsbCopyWith<$Res> implements $FidoViaCopyWith<$Res> {
  factory $FidoVia_UsbCopyWith(FidoVia_Usb value, $Res Function(FidoVia_Usb) _then) = _$FidoVia_UsbCopyWithImpl;
@useResult
$Res call({
 String path
});




}
/// @nodoc
class _$FidoVia_UsbCopyWithImpl<$Res>
    implements $FidoVia_UsbCopyWith<$Res> {
  _$FidoVia_UsbCopyWithImpl(this._self, this._then);

  final FidoVia_Usb _self;
  final $Res Function(FidoVia_Usb) _then;

/// Create a copy of FidoVia
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? path = null,}) {
  return _then(FidoVia_Usb(
path: null == path ? _self.path : path // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class FidoVia_Windows extends FidoVia {
  const FidoVia_Windows(): super._();
  






@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is FidoVia_Windows);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
    return 'FidoVia.windows()';
}


}




// dart format on
