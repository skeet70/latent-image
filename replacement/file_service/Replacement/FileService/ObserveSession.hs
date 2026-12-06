{-# LANGUAGE OverloadedStrings #-}

-- | file-service-observe's session: how it boots the DAT, its reset observation's spec and each step's watch.
module Replacement.FileService.ObserveSession
  ( Session (..)
  , sessionCommand
  , GuestRange (..)
  , parseGuestRange
  , mergeRanges
  , ObservedSite (..)
  , observationSpec
  , watchBegin
  ) where

import Data.Aeson (ToJSON (..), Value, object, (.=))
import qualified Data.Aeson as A
import qualified Data.Aeson.Key as K
import qualified Data.ByteString.Lazy.Char8 as BLC
import Data.List (sort)
import qualified Data.Map.Strict as M
import qualified Data.Text as T
import Data.Word (Word32)
import Emulation.BridgeBoot (BridgeBoot (..), bridgeBootArguments, composedSession)
import Emulation.PresentationSites (PresentationSites)
import Numeric (showHex)

-- | A bridge launcher the caller names, which boots the DAT alone, or xm1-viewer's fresh-boot composed session with a
-- composed image's presentation sites.
data Session = NamedBridge FilePath | ComposedSession PresentationSites

-- | The executable and arguments that fresh-boot BOOT's DAT under the reset observation SPEC.
sessionCommand :: Session -> BridgeBoot -> FilePath -> (FilePath, [String])
sessionCommand session boot spec = (executable, arguments ++ ["--reset-observation", spec])
  where
    (executable, arguments) = case session of
      NamedBridge launcher -> (launcher, bridgeBootArguments boot {bootFresh = True, bootPresentation = Nothing})
      ComposedSession sites -> composedSession sites boot

-- | A half-open guest address range.
data GuestRange = GuestRange Word32 Word32 deriving (Eq, Ord, Show)

instance ToJSON GuestRange where
  toJSON (GuestRange low high) = toJSON [low, high]

-- | `[LOW,HIGH]` with LOW below HIGH.
parseGuestRange :: String -> Either String GuestRange
parseGuestRange text = case A.eitherDecode (BLC.pack text) of
  Right [low, high] | low < high -> Right (GuestRange low high)
  Right _ -> Left "a guest range is [LOW,HIGH] with LOW below HIGH"
  Left problem -> Left problem

-- | Sorted, with overlapping and adjacent ranges joined.
mergeRanges :: [GuestRange] -> [GuestRange]
mergeRanges = reverse . foldl' join [] . sort
  where
    join (GuestRange s e : done) (GuestRange s' e') | s' <= e = GuestRange s (max e e') : done
    join done range = range : done

-- | A traced site's label, and the state reads and entry/return capture of its hits if it has them.
data ObservedSite = ObservedSite {siteAddress :: Word32, siteLabel :: String, siteDetail :: Maybe (Value, Value)}

siteKey :: Word32 -> K.Key
siteKey a = K.fromString ("0x" ++ showHex a "")

-- | The reset observation's spec: SITES, where a later site at an address replaces an earlier one's label, the hit
-- limit, WRITES, FETCHES, READ ranges watched for writes as well, and the watch limit.
observationSpec :: [ObservedSite] -> Int -> [GuestRange] -> [GuestRange] -> [GuestRange] -> Int -> Value
observationSpec sites hitLimit writes fetches readRanges watchLimit =
  object $
    [ "schema" .= (1 :: Int)
    , "sites" .= object [siteKey a .= label | (a, label) <- M.toList (M.fromList [(siteAddress s, siteLabel s) | s <- sites])]
    , "reads" .= object [siteKey (siteAddress s) .= r | s <- sites, Just (r, _) <- [siteDetail s]]
    , "captures" .= object [siteKey (siteAddress s) .= c | s <- sites, Just (_, c) <- [siteDetail s]]
    , "task" .= ("logical" :: T.Text)
    , "hit_limit" .= hitLimit
    , "write_ranges" .= (writes ++ readRanges)
    , "fetch_ranges" .= fetches
    , "watch_limit" .= watchLimit
    ]
      ++ ["read_ranges" .= readRanges | not (null readRanges)]

-- | A step's watch over the fixed views of WRITES, FETCHES, and READ ranges watched for writes as well.
watchBegin :: Int -> [GuestRange] -> [GuestRange] -> [GuestRange] -> Value
watchBegin limit writes fetches readRanges =
  object $
    [ "command" .= ("watch-begin" :: T.Text), "views" .= ("fixed" :: T.Text), "limit" .= limit
    , "ranges" .= mergeRanges (writes ++ readRanges ++ fetches)
    , "write_ranges" .= (writes ++ readRanges), "fetch_ranges" .= fetches
    ]
      ++ ["read_ranges" .= readRanges | not (null readRanges)]
