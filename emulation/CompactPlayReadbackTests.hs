{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Monad (unless)
import Data.Aeson (Value (..))
import qualified Data.Aeson.KeyMap as KM
import Data.Bits (shiftR)
import qualified Data.ByteString as B
import Data.Either (isLeft)
import Data.Word (Word32)
import Emulation.CompactPlayReadback (qualifyCompactPlay, qualifyPlayFiles)
import Emulation.PlayPlan (Browsing (..))

main :: IO ()
main = do
  let check label holds = unless holds (fail label)
      fileHeader = [0x31464d58, 9, 2, 0, 2, 8, 0, 0]
      fileRows = [4,1,91,3,0,0x4200,8,8, 4,1,91,3,8,0x4208,24,24]
      preview = [4,0,0x8000,16,0x8000,16,0x9000,0x00060008,128,96,0,0,0,0,9,1]
      full = [4,1,0x4200,32,0x4200,32,0x9000,0x00100020,1024,1024,0,0,0,0,9,1]
      valid = encodeWords (fileHeader ++ fileRows ++ preview ++ full)
      readback expected bytes = qualifyCompactPlay expected (B.take 152 (B.drop 12 bytes)) bytes (B.take 156 (B.drop 8 bytes))
      files expected bytes = qualifyPlayFiles FirstPhotoOnly expected (B.drop 12 bytes) bytes (B.drop 8 bytes)
      fileOnly = encodeWords (fileHeader ++ fileRows)
      overwrite offset value = B.take offset valid <> encodeWords [value] <> B.drop (offset+4) valid
  check "the closed generations feed the full decode rather than the copied preview" $ case readback 9 valid of
    Right (Object fields) -> KM.lookup "source_bytes" fields == Just (Number 32)
      && KM.lookup "full_bytes" fields == Just (Number 1024)
      && KM.lookup "preview_bytes" fields == Just (Number 96)
    _ -> False
  check "a truncated USB payload claims no decode" (isLeft (readback 9 (B.take 223 valid)))
  check "a changing commit phase invalidates the stopped snapshot" $ isLeft
    (qualifyCompactPlay 9 (B.take 152 (B.drop 12 (overwrite 160 3))) valid (B.take 156 (B.drop 8 valid)))
  check "a stale build cannot claim this boot" (isLeft (readback 10 valid))
  check "a refusal including recorder exhaustion cannot claim a decode" (isLeft (readback 9 (overwrite 24 9)))
  check "an adjacent short handback cannot cover the source" (isLeft (readback 9 (overwrite 92 23)))
  check "a reopen at offset zero cannot cover the second extent" (isLeft (readback 9 (overwrite 80 0)))
  check "reusing the same index for a different file cannot join two read spans" (isLeft (readback 9 (overwrite 72 92)))
  check "a release without an endpoint cannot establish completion" (isLeft (readback 9 (overwrite 196 0)))
  check "an unproved semaphore signal cannot establish release" (isLeft (readback 9 (overwrite 212 (maxBound - 42))))
  check "a file-only read claims contiguous bytes and no decoder result" $ case files 9 fileOnly of
    Right (Object fields) -> KM.lookup "source_bytes" fields == Just (Number 32)
      && KM.lookup "full_bytes" fields == Nothing
    _ -> False
  check "the stand-alone witness refuses a torn second file lifetime" $ isLeft
    (qualifyPlayFiles FirstPhotoOnly 9 (B.drop 12 fileOnly) fileOnly (B.drop 8 (B.take 96 (overwrite 64 3))))
  let refusal value = B.take 24 fileOnly <> encodeWords [value] <> B.drop 28 fileOnly
      browsed bytes = qualifyPlayFiles AnotherPhoto 9 (B.drop 12 bytes) bytes (B.drop 8 bytes)
  check "a third open is what another photo leaves, and only it" $
    [value | value <- [0 .. 9], not (isLeft (browsed (refusal value)))] == [9]
  check "a third open is refused when no other photo was opened" $
    [value | value <- [0 .. 9], not (isLeft (files 9 (refusal value)))] == [0]
  check "the file-only result cannot claim a decode from another image" (isLeft (files 9 valid))

encodeWords :: [Word32] -> B.ByteString
encodeWords = B.pack . concatMap (\word -> [fromIntegral (word `shiftR` shift) | shift <- [0,8,16,24]])
