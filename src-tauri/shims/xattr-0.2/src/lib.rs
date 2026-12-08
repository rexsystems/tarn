//! xattr 0.2 used `libc::ENOATTR`, which current libc no longer has on Linux.
//! The 1.x API is a superset, so re-export it.
pub use xattr1::*;
