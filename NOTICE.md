# Echoline license notice

Echoline is free software: you can redistribute it and/or modify it under the terms of the
GNU General Public License, version 3, as published by the Free Software Foundation
(see [LICENSE](LICENSE)). Anyone who distributes Echoline or a modified version of it, for
money or not, must make the complete source code available under the same license.

Echoline is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY; without
even the implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
GNU General Public License for more details.

## Third-party code

The driver in `driver/` started as a fork of Microsoft's `audio/simpleaudiosample` from
[Windows-driver-samples](https://github.com/microsoft/Windows-driver-samples), which is under
the MIT license. Its original license and copyright notice are kept in
[driver/LICENSE.upstream](driver/LICENSE.upstream) and apply to those parts.

### Steinberg ASIO SDK

The ASIO® definitions in `engine/crates/asio-abi/` are derived from `common/asio.h` and
`common/iasiodrv.h` of the Steinberg ASIO SDK 2.3.5, (c) 2026 Steinberg Media Technologies GmbH.
Steinberg offers the SDK under its own license or, alternatively, under the GNU General Public
License version 3. Echoline uses it under the GNU General Public License version 3. The definitions
were translated to Rust and shortened for Echoline on 2026-12-27. The SDK's license text is in
[engine/crates/asio-abi/LICENSE.asiosdk](engine/crates/asio-abi/LICENSE.asiosdk).

ASIO is a registered trademark of Steinberg Media Technologies GmbH. The GNU General Public License
does not cover the ASIO name and logo.
