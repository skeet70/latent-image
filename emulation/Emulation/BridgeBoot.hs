{-# LANGUAGE GHC2021 #-}

-- | The FujiMod bridge's command line for one boot of an installed DAT.
module Emulation.BridgeBoot
  ( BridgeBoot (..)
  , bridgeBootArguments
  , composedSession
  , composedSessionBridge
  ) where

import Emulation.PresentationSites (PresentationSites, presentationSitesArguments)
import FujiModPaths (fujimodRamPushBridge)

-- | The run document and boot ROM, the installed DAT and adjustment NAND, the output and attach-checkpoint directories,
-- a fresh boot or the keyed attach checkpoint, the virtual card if any and the owned presentation sites if any.
data BridgeBoot = BridgeBoot
  { bootRunDocument :: FilePath
  , bootRom :: FilePath
  , bootDat :: FilePath
  , bootNand :: FilePath
  , bootOutput :: FilePath
  , bootCheckpoints :: FilePath
  , bootFresh :: Bool
  , bootCard :: Maybe FilePath
  , bootPresentation :: Maybe PresentationSites
  } deriving (Eq, Show)

bridgeBootArguments :: BridgeBoot -> [String]
bridgeBootArguments boot =
  [ "--run", bootRunDocument boot
  , "--boot-rom", bootRom boot
  , "--installed-dat", bootDat boot
  , "--adjustment-nand", bootNand boot
  , "--output", bootOutput boot
  , "--ram-push-checkpoints", bootCheckpoints boot
  ] ++ ["--fresh-boot" | bootFresh boot]
    ++ maybe [] (\card -> ["--sd-card-image", card]) (bootCard boot)
    ++ maybe [] presentationSitesArguments (bootPresentation boot)

-- | The bridge xm1-viewer's FujiMod sessions run.
composedSessionBridge :: FilePath
composedSessionBridge = fujimodRamPushBridge

-- | xm1-viewer's fresh-boot composed session (`--ram-push-e2e --fujimod --fresh-boot --composed-elf
-- --composed-publications`) for BOOT's DAT: a fresh boot with the composed image's presentation sites, nothing pushed.
composedSession :: PresentationSites -> BridgeBoot -> (FilePath, [String])
composedSession sites boot = (composedSessionBridge, bridgeBootArguments boot {bootFresh = True, bootPresentation = Just sites})
