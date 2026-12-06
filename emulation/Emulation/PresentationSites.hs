{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}

-- | The owned frame-step sites the FujiMod bridge's presented-frame tracker accepts.
module Emulation.PresentationSites
  ( PresentationInstruction (..)
  , PresentationSites (..)
  , presentationSitesArguments
  ) where

import Data.Aeson (encode, object, (.=))
import qualified Data.ByteString.Lazy.Char8 as BLC
import Data.Word (Word32)
import Numeric (showHex)

-- | An instruction the FujiMod presentation tracker observes and the A32 word it must hold.
data PresentationInstruction = PresentationInstruction
  { presentationPc :: Word32
  , presentationWord :: Word32
  } deriving (Eq, Show)

-- | The branch published over stock 0x006d7920, the owned AfterWait and Finish instructions, and the owned
-- stage-0 hand-off return and front-byte store.
data PresentationSites = PresentationSites
  { publishedEnter :: Word32
  , ownedAfterWait :: PresentationInstruction
  , ownedFinish :: PresentationInstruction
  , ownedHandOffReturn :: PresentationInstruction
  , ownedFrontStore :: PresentationInstruction
  } deriving (Eq, Show)

-- | The FujiMod bridge's `--presentation-sites` argument.
presentationSitesArguments :: PresentationSites -> [String]
presentationSitesArguments configured =
  [ "--presentation-sites", BLC.unpack (encode (object
    [ "published_enter" .= hex (publishedEnter configured)
    , "after_wait" .= siteJson (ownedAfterWait configured)
    , "finish" .= siteJson (ownedFinish configured)
    , "hand_off_return" .= siteJson (ownedHandOffReturn configured)
    , "front_store" .= siteJson (ownedFrontStore configured) ])) ]
  where
    siteJson owned = object ["pc" .= hex (presentationPc owned), "word" .= hex (presentationWord owned)]
    hex value = let digits = showHex value "" in "0x" ++ replicate (8 - length digits) '0' ++ digits
