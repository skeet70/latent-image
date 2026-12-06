{-# LANGUAGE OverloadedStrings #-}

module Main (main) where

import Control.Monad (forM, forM_, unless, when)
import qualified Data.Aeson as J
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy as L
import Data.List (isPrefixOf, partition, sortOn)
import Data.Word (Word32)
import qualified FujiAF.FirstStage as F
import Numeric (readHex)
import Replacement.RtosOwnFirst.Regions (Domain (..), GuestAddress (..), extentStart, hexText)
import Replacement.RtosPlatform.Bank (Bank (..), bankEntries, parseBank)
import Replacement.RtosPlatform.Place
import Replacement.RtosPlatform.Union
import System.Environment (getArgs)
import System.Exit (die)

main :: IO ()
main = do
  args <- getArgs
  case args of
    [carriersPath, domainText, readelfPath, bankSymbolsPath, output, manifest] -> do
      carriers <- B.readFile carriersPath
      union <- either (die . show) pure (parseUnion carriers)
      bank <- either (die . show) pure . parseBank =<< B.readFile bankSymbolsPath
      domain <- case domainText of
        "a" -> pure DomainA
        "b" -> pure DomainB
        _ -> die "domain must be a or b"
      let dm = domainMap union domain
          tagged = groupedRuns dm
          pooled = not (null (mapPrunedEntries dm))
          runExtents = map snd tagged
          reservedGroups = map fst (unionReserved union)
          declared = concatMap snd (unionReserved union)
          reservedSection s = any (`isPrefixOf` sectionName s) declared
          groupsFor name = [group | (group, names) <- unionReserved union, any (`isPrefixOf` name) names]
      forM_ [e | e <- mapEntries dm, entryPinned e] $ \e ->
        unless (entryGroup e `elem` reservedGroups)
          (die ("pinned entry " ++ entryName e ++ " belongs to a group without reserved prefixes"))
      case activeEntries dm of
        [] -> die "carrier union has no entries"
        (firstEntry : _) -> do
          text <- C.readFile readelfPath
          sections <- either (die . show) pure (parseSections text)
          forM_ sections $ \section ->
            when (length (groupsFor (sectionName section)) > 1)
              (die ("section " ++ sectionName section ++ " matches more than one reserved group"))
          let (reserved, free) = partition reservedSection sections
              groupRuns group = [i | (i, (g, _)) <- zip [0 ..] tagged, g == group]
          pinRuns <- forM [e | e <- mapEntries dm, entryPinned e] $ \e ->
            case [i | (i, extent) <- zip [0 ..] runExtents, extentStart extent == offsetBy 4 (entryAddress e)] of
              [i] -> pure (entryGroup e, entrySection e, i)
              _ -> die ("no carrier run starts four bytes after the pinned entry " ++ entryName e)
          reservedPlacements <- fmap concat $ forM (unionReserved union) $ \(group, names) -> do
            let bound = [s | s <- reserved, any (`isPrefixOf` sectionName s) names]
                pins = [(name, i) | (g, name, i) <- pinRuns, g == group]
            either (die . show) pure (placeReserved runExtents pins (groupRuns group) bound)
          let reservedRuns = concatMap groupRuns reservedGroups
              openRuns = [i | i <- [0 .. length runExtents - 1], i `notElem` reservedRuns]
          freePlacements <- either (die . show) pure $
            if pooled then solvePooledSections 50000 runExtents free else solveOpenSections 50000 runExtents openRuns free
          let placements = reservedPlacements ++ freePlacements
          either (die . show) (const (pure ())) (admitPlacement runExtents sections placements)
          bankLines <- forM (bankEntries union domain) $ \e ->
            case [F.symbolAddress s | s <- bankSymbols bank, F.symbolName s == entrySymbol e, F.symbolSize s > 0] of
              [address] -> pure (entrySymbol e ++ " = " ++ addressText (GuestAddress address) ++ ";")
              _ -> die ("the bank link lacks exactly one body for " ++ entrySymbol e)
          let entryLines =
                [ "  .veneer_" ++ slug (entryVeneer e) ++ " " ++ addressText (entryAddress e) ++ " : { KEEP(*(.veneer." ++ slug (entryVeneer e) ++ ")) }"
                | e <- activeEntries dm
                ]
              installedExternals =
                [ (externalName e, target e) | e <- mapExternals dm, externalName e /= target e ]
              target e
                | pooled && externalKind e == OwnedEntry
                , [owned] <- [entrySymbol entry | entry <- mapEntries dm, entryAddress entry == externalAddress e] = owned
                | otherwise = addressText (externalAddress e)
              externalLines = [name ++ " = " ++ address ++ ";" | (name, address) <- installedExternals]
              (header, placed, footer) =
                let (prefix, rest) = splitAt 2 (lines (renderScript runExtents placements))
                 in (prefix, takeWhile (not . isPrefixOf "  /DISCARD/") rest, dropWhile (not . isPrefixOf "  /DISCARD/") rest)
              discardedVeneers = "  /DISCARD/ : { *(.veneer.*) }"
              body = unlines $
                [ "ENTRY(" ++ entryVeneer firstEntry ++ ")" ]
                  ++ header
                  ++ sortOn (readAddress . words) (entryLines ++ placed)
                  ++ [discardedVeneers | pooled]
                  ++ footer
                  ++ externalLines
                  ++ bankLines
          writeFile output body
          L.writeFile manifest (J.encode (placementValue runExtents placements) <> L.singleton 10)
    _ -> die "usage: place-platform CARRIERS a|b READELF_TEXT BANK_SYMBOLS OUT_LD OUT_MANIFEST"
  where
    offsetBy :: Word32 -> GuestAddress -> GuestAddress
    offsetBy n (GuestAddress value) = GuestAddress (value + n)
    slug value = drop (length ("xm1_platform_veneer_" :: String)) value
    addressText (GuestAddress value) = hexText value
    readAddress :: [String] -> Word32
    readAddress (_ : address : _) = case readHex (drop 2 address) of
      [(value, "")] -> value
      _ -> 0
    readAddress _ = 0
