-- | RowCensus's hazard rule and its dispositions file.
--
-- A disposition line is `SITE TARGET TEXT...`. Into a retired row, TEXT is a name. Into the interior of an entry
-- row, TEXT starts with a citation of how the referencing value is used, checked against the image:
--
-- * `offset ADDRESS`: the reference is a movw/movt formation into register r, and the instruction at ADDRESS, at
--   most 64 bytes after it, is a load or store whose offset register is r.
-- * `base ADDRESS`: the reference is a movw/movt formation into r, and the instruction at ADDRESS, at most 64
--   bytes after it, adds r to another register that is not pc.
-- * `table START`: the reference is a data word at or after START, and no pc-relative load reads it.
module RowCensusRules
  ( Citation (..)
  , Disposition (..)
  , parseDisposition
  , citationHolds
  , hazardOf
  ) where

import qualified A32
import Data.Word (Word32)
import Numeric (readHex)

data Citation = CiteOffset Word32 | CiteBase Word32 | CiteTable Word32 deriving (Eq, Show)

data Disposition = Disposition {dispositionText :: String, dispositionCitation :: Maybe Citation} deriving (Eq, Show)

readAddress :: String -> Maybe Word32
readAddress ('0' : 'x' : digits) = case readHex digits of
  [(value, "")] -> Just value
  _ -> Nothing
readAddress _ = Nothing

parseDisposition :: String -> Maybe ((Word32, Word32), Disposition)
parseDisposition line = case words line of
  site : target : text@(_ : _) -> do
    key <- (,) <$> readAddress site <*> readAddress target
    let citation = case text of
          "offset" : at : _ -> CiteOffset <$> readAddress at
          "base" : at : _ -> CiteBase <$> readAddress at
          "table" : start : _ -> CiteTable <$> readAddress start
          _ -> Nothing
    pure (key, Disposition (unwords text) citation)
  _ -> Nothing

-- | Whether the citation holds for the reference at SITE of kind KIND (`formation` or `literal`), given the image's
-- words and the sites some pc-relative load reads.
citationHolds :: (Word32 -> Maybe Word32) -> (Word32 -> Bool) -> String -> Word32 -> Citation -> Bool
citationHolds wordAt literalLoaded kind site citation = case citation of
  CiteOffset at -> following at && case (formed, decodeAt at) of
    (Just r, Just (A32.Load _ _ _ _ base (A32.OffsetRegister _ rm _ _) _)) -> rm == r && base /= A32.pc
    (Just r, Just (A32.Store _ _ _ base (A32.OffsetRegister _ rm _ _) _)) -> rm == r && base /= A32.pc
    _ -> False
  CiteBase at -> following at && case (formed, decodeAt at) of
    (Just r, Just (A32.DataProcessing _ A32.ADD _ _ rn (A32.ShiftedImmediate rm A32.LSL 0))) ->
      (rm == r && rn /= A32.pc && rn /= r) || (rn == r && rm /= A32.pc && rm /= r)
    _ -> False
  CiteTable start -> kind == "literal" && start <= site && not (literalLoaded site)
  where
    decodeAt address = A32.decode address <$> wordAt address
    following at = site < at && at <= site + 64
    formed
      | kind /= "formation" = Nothing
      | otherwise = case decodeAt site of
          Just (A32.MoveTop _ r _) -> Just r
          Just (A32.MoveWide _ r _) -> Just r
          _ -> Nothing

-- | ROW_KIND, the target's class and its disposition with whether its citation holds. An interior reference into an
-- entry row and an aligned non-entry reference into a retired row are hazards unless disposed; into an entry row
-- the disposition's citation must hold.
hazardOf :: String -> String -> Word32 -> Maybe (Disposition, Bool) -> Bool
hazardOf rowKind cls target disposed = case rowKind of
  "entry" -> cls == "same-function-block" && not (maybe False snd disposed)
  "retired" -> target `mod` 4 == 0 && cls /= "published-entry" && disposed == Nothing
  _ -> False
