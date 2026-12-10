-- | Command line of xm1-key-press-e2e and the run document and card it hands the RAM-push bridge.
module Emulation.KeyPressOptions
  ( Options (..)
  , usage
  , parseOptions
  , bridgeInputArguments
  ) where

import Data.Maybe (fromMaybe)

data Options = Options
  { optNand :: Maybe FilePath
  , optReceipt :: Maybe FilePath
  , optFirmware :: Maybe FilePath
  , optFresh :: Bool
  , optSdRamImage :: Maybe FilePath
  , optCommitted :: Bool
  , optComposed :: Maybe (FilePath, FilePath)
  , optRunDocument :: Maybe FilePath
  , optCard :: Maybe FilePath
  , optExclude :: [String]
  } deriving (Eq, Show)

usage :: String
usage = unlines
  [ "xm1-key-press-e2e --installed-nand NAND --receipt-output DIR [--firmware DAT] [--fresh-boot [--committed-nand] [--sd-ram-image FFBOOT]]"
  , "    [--composed-elf ELF --composed-publications JSON] [--fujimod-run-document RUN] [--sd-card-image CARD] [--exclude CONTROL]..."
  , "Boots the emulated X-M1 1.50 to its ordinary-boot ff80 attach on the FujiMod bridge and,"
  , "per press-key control, compares the bridge's stock input stimulus with press-key from one snapshot."
  , "NAND must carry stored 0xf7 != 0. --committed-nand boots it as a committed NAND export with programmed"
  , "settings; --sd-ram-image swaps an SD-boot RAM image in at the ROM handoff (DAT then supplies only the NAND)."
  , "--composed-elf/--composed-publications name the composed bank the image carries, whose render-frame"
  , "presentation sites the bridge then admits. --fujimod-run-document replaces the canonical FujiMod run"
  , "document (a body-state scenario's, for example); --sd-card-image inserts CARD, which the bridge may write,"
  , "else the boot is cardless. --exclude leaves a control (its receipt label, e.g. q) out of every pass; the receipt"
  , "lists it. Inputs and the new DIR belong beneath private-data/."
  , "Holds one emulator slot. No camera or USB I/O."
  ]

parseOptions :: [String] -> Either String Options
parseOptions = go (Options Nothing Nothing Nothing False Nothing False Nothing Nothing Nothing [])
  where
    go options [] = Right options
    go options ("--installed-nand" : value : rest) = go options { optNand = Just value } rest
    go options ("--receipt-output" : value : rest) = go options { optReceipt = Just value } rest
    go options ("--firmware" : value : rest) = go options { optFirmware = Just value } rest
    go options ("--fresh-boot" : rest) = go options { optFresh = True } rest
    go options ("--committed-nand" : rest) = go options { optCommitted = True } rest
    go options ("--sd-ram-image" : value : rest) = go options { optSdRamImage = Just value } rest
    go options ("--composed-elf" : elf : "--composed-publications" : publications : rest) =
      go options { optComposed = Just (elf, publications) } rest
    go options ("--fujimod-run-document" : value : rest)
      | optRunDocument options == Nothing = go options { optRunDocument = Just value } rest
    go options ("--sd-card-image" : value : rest)
      | optCard options == Nothing = go options { optCard = Just value } rest
    go options ("--exclude" : value : rest)
      | value `notElem` optExclude options = go options { optExclude = optExclude options ++ [value] } rest
    go _ (argument : _) = Left ("unknown, repeated or incomplete option: " ++ argument ++ "\n" ++ usage)

-- | The bridge's `--run` document (CANONICAL unless the options name one) and its card, if any.
bridgeInputArguments :: FilePath -> Options -> [String]
bridgeInputArguments canonical options =
  ["--run", fromMaybe canonical (optRunDocument options)]
    ++ maybe [] (\card -> ["--sd-card-image", card]) (optCard options)
