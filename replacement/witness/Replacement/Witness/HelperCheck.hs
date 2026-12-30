-- | The runtime-helper check's words (`page::check` in `src/page.rs`) by name.
module Replacement.Witness.HelperCheck
  ( Half (..)
  , CheckWord (..)
  , checkWord
  , helperName
  , checkFields
  ) where

import Data.Bits (shiftR, testBit, (.&.))
import Data.Word (Word32)
import Numeric (showHex)

-- | One core's half of the journal word. `halfHelper` is the first helper that failed (0 for none), or the one the check
-- was in if it had not ended.
data Half = Half {halfStarted :: Bool, halfEnded :: Bool, halfHelper :: Word32, halfFailures :: Word32} deriving (Eq, Show)

-- | Core 0's half, core 1's, and the Thumb probe's outcome, `Nothing` when it did not run.
data CheckWord = CheckWord {checkCore0 :: Half, checkCore1 :: Half, checkThumb :: Maybe Bool} deriving (Eq, Show)

checkWord :: Word32 -> CheckWord
checkWord w = CheckWord (half w) (half (w `shiftR` 16)) (if testBit w 14 then Just (testBit w 15) else Nothing)
  where
    half h = Half (testBit h 12) (testBit h 13) (h .&. 0x3f) (h `shiftR` 6 .&. 0x3f)

-- | The helper a row's number names (`check.rs`).
helperName :: Word32 -> String
helperName number = case drop (fromIntegral number) names of
  name : _ | number > 0 -> name
  _ -> "helper " ++ show number
  where
    names = "" : map ("image 4 " ++) image4 ++ map ("loader A " ++) loader ++ map ("loader B " ++) loader
    loader = ["fill", "copy", "compare", "uidiv", "uidivmod"]
    image4 =
      [ "string_copy_end", "string_copy_padded", "string_append", "string_append_bounded", "string_compare", "string_equal", "string_starts_with", "ascii_upper", "string_equal_ignoring_case", "ascii_lower"
      , "string_compare_bounded", "string_compare_bounded_ignoring_case", "string_length", "string_find_first", "string_find_last", "string_find_string"
      , "copy_bytes", "fill_u16", "fill_u32", "fill_bytes", "format_decimal", "compare_bytes", "string16_copy_end"
      , "string16_append", "string16_compare", "string16_length", "string16_copy_padded", "idiv", "idivmod", "ldivmod", "uldivmod" ]

-- | The check's lamp frame by name: the helper and what differed, or the Thumb probe, which says nothing about a helper.
checkFields :: [Word32] -> [(String, String)]
checkFields [] = []
checkFields (code : rest)
  | unit == thumbProbe = ("thumb_probe", ["not entered", "did not return", "wrong result"] !! fromIntegral (min 2 line))
      : zip ["taken_result", "not_taken_result"] (map hex rest)
  | unit == helperCheck =
      [("check_core", if testBit code 12 then "1" else "0"), (if hung then "stopped_in" else "failed", helperName (line .&. 0x3f))]
        ++ [("differs", unwords [name | (bit, name) <- zip [8 ..] ["result", "register", "flags", "preserved", "memory"], testBit line bit]) | not hung]
        ++ concat (zipWith ($) [\state -> [("failed_helpers", show (state `shiftR` 16 .&. 0x3f)) | not hung], \r0 -> [("returned", hex r0) | not hung]] rest)
  | otherwise = [("unit", hex unit)]
  where
    unit = code `shiftR` 14 .&. 0x1f
    line = code `shiftR` 19
    hung = testBit line 7
    helperCheck = 0x1b
    thumbProbe = 0x1c
    hex w = "0x" ++ showHex w ""
