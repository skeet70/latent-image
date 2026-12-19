{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Monad (unless)
import qualified Data.ByteString as B
import Data.Bits (complement)
import Data.List (isInfixOf)
import qualified Data.Map.Strict as M
import Data.Word (Word8, Word16, Word32)
import Replacement.FixedImage.Record (crc32)
import StartupJournal

le32 :: Word32 -> B.ByteString
le32 value = B.pack [fromIntegral (value `div` 256 ^ i) | i <- [0 .. 3 :: Int]]

le16 :: Word16 -> B.ByteString
le16 value = B.pack [fromIntegral (value `div` 256 ^ i) | i <- [0 .. 1 :: Int]]

seedSlot :: B.ByteString
seedSlot = body <> le32 (crc32 body)
  where body = "XM1JNL01BOOTJ001" <> le32 1 <> B.replicate (4092 - 20) 0

emptySlot :: B.ByteString
emptySlot = B.concat [B.replicate 512 (fromIntegral (0xa0 + index)) | index <- [0 .. 7 :: Int]]

generationSlot :: Word32 -> Word32 -> Word32 -> [(Word32, Word16, Word8, Word32, Word32)] -> B.ByteString
generationSlot generation build tick records = body <> le32 (crc32 body)
  where
    header = "XM1JNL01BOOTJ002" <> le32 generation <> le32 build <> le32 tick <> le32 0 <> le32 0 <> le32 15126528
    ringHeader = B.concat (map le32 [16, 128, fromIntegral (length records), 0, 0, 0x4b434954, 2996400, 0])
    recordBytes = B.concat [le32 clock <> le16 site <> B.singleton kind <> B.singleton 0 <> le32 a <> le32 b
                           | (clock, site, kind, a, b) <- records]
    padded = header <> B.replicate (168 - B.length header) 0 <> ringHeader <> recordBytes
    body = padded <> B.replicate (4092 - B.length padded) 0

flipAt :: Int -> B.ByteString -> B.ByteString
flipAt at bytes = B.take at bytes <> B.singleton (complement (B.index bytes at)) <> B.drop (at + 1) bytes

status :: B.ByteString -> B.ByteString -> String
status a b = recoveryStatus (startupSlots M.empty a b)

reason :: B.ByteString -> B.ByteString -> String
reason a b = recoveryReason (startupSlots M.empty a b)

invalidReason :: B.ByteString -> B.ByteString -> String
invalidReason a b = case recoverySlotA (startupSlots M.empty a b) of
  SlotInvalid text -> text
  _ -> ""

invalidReasonB :: B.ByteString -> B.ByteString -> String
invalidReasonB a b = case recoverySlotB (startupSlots M.empty a b) of
  SlotInvalid text -> text
  _ -> ""

expect :: String -> Bool -> IO ()
expect name ok = unless ok (ioError (userError ("failed: " ++ name)))

contains :: String -> String -> Bool
contains = isInfixOf

main :: IO ()
main = do
  let two = generationSlot 2 7 10 []
      three = generationSlot 3 7 20 []
      otherBuild = generationSlot 2 8 10 []
      corrupt = flipAt 100 three
      unknownKind = generationSlot 3 7 20 [(1, 0x0a01, 0xff, 0, 0)]
      unknownKindSecond = generationSlot 3 7 20 [(1, 0x0a01, 1, 0, 0), (2, 0x0a01, 0xff, 0, 0)]
  expect "A seed and B empty is seed" (status seedSlot emptySlot == "seed")
  expect "A seed and B generation 2 is attach-checkpoint" (status seedSlot two == "attach-checkpoint")
  expect "A generation 3 and B generation 2 of one build is complete" (status three two == "complete")
  expect "equal ticks are complete" (status (generationSlot 3 7 10 []) two == "complete")
  expect "A invalid and B generation 2 is torn-final" (status corrupt two == "torn-final")
  expect "A seed and B invalid is newer-invalid" (status seedSlot corrupt == "newer-invalid")
  expect "a B corrupted before transaction 2 leaves A seed and reads newer-invalid"
    (status seedSlot (flipAt 100 two) == "newer-invalid")
  expect "the corrupted B names its CRC" (contains "CRC" (invalidReasonB seedSlot (flipAt 100 two)))
  expect "A empty and B empty is inconsistent" (status emptySlot emptySlot == "inconsistent")
  expect "A generation 2 and B generation 2 is inconsistent" (status two two == "inconsistent")
  expect "A generation 3 and B generation 3 is inconsistent" (status three three == "inconsistent")
  expect "A generation 3 and B invalid is inconsistent" (status three corrupt == "inconsistent")
  expect "a build mismatch is inconsistent" (status three otherBuild == "inconsistent")
  expect "the build mismatch reason names the builds" (contains "builds differ" (reason three otherBuild))
  expect "a backward tick is inconsistent" (status three (generationSlot 2 7 30 []) == "inconsistent")
  expect "the backward tick reason names the tick" (contains "tick" (reason three (generationSlot 2 7 30 [])))
  expect "a later B generation is inconsistent" (status three (generationSlot 3 7 10 []) == "inconsistent")
  expect "an unknown kind makes its generation invalid" (status unknownKind two == "torn-final")
  expect "the unknown kind reason names the record index" (contains "record 0" (invalidReason unknownKind two))
  expect "an unknown kind after a known record names its index"
    (contains "record 1" (invalidReason unknownKindSecond two))
  expect "an empty A with B generation 2 is inconsistent" (status emptySlot two == "inconsistent")
  putStrLn "startup journal tests passed"
