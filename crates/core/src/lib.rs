//! Finds iPhone Live Photo clips that overlap, and merges clips in capture
//! order. It does not print: the programs that use it show the results.

pub mod ffmpeg;
pub mod frames;
pub mod merge;
pub mod picture;
pub mod probe;
pub mod timeline;

#[cfg(feature = "test-utils")]
pub mod test_clips;
