module Main (main) where

-- | The checked-in catalog's C1 declarations. Every bank evidence entry has, per variant of the bank in the manifest,
-- one copy that differs only in its image, except the entries C1 declares itself (`ownEvidence`); and the variants'
-- guard continuations are `guard-check`'s `continuingGuards`, with the stock words the entries file pins at both
-- words of each.

import Control.Monad (forM_, unless)
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import qualified FujiAF.Host as H
import Replacement.Saclac.Artifact (Continuation (..), continuingGuards)
import ShimCatalog
import StockEntries (StockEntries (..), hexWord)

bank :: ImageId
bank = ImageId "//replacement/saclac:saclac-image"

-- | Bank evidence the variants replace with their own, by row and kind: the bank's dispatcher row (C1's dispatchers
-- and site exceptions are `saclac-c1-dispatched-retained-targets`), its reference set (C1's telemetry wrappers reach
-- stock through dispatchers, so its definite references differ) and its exports (C1 exports `XM1_LENS_ABSENT_ONLY`
-- and its hooks in place of the lens-safety marker).
ownEvidence :: [(ShimId, EvidenceKind)]
ownEvidence =
  [ (ShimId "saclac-dispatched-retained-targets", RetainedEntry)
  , (ShimId "saclac-linked-retained-references", RetainedEntry)
  , (ShimId "saclac-linked-abi", Export) ]

main :: IO ()
main = do
  units <- loadUnits "."
  Manifest images _ <- readJson "replacement/shim-images.json"
  stock <- readJson "replacement/stock-entries.json" :: IO StockEntries
  let variants = [imageId image | image <- images, imageVariantOf image == Just bank]
      rows = concatMap unitRows units
      own row evidence = (rowId row, evidenceKind evidence) `elem` ownEvidence
  unless (length variants == 2) (H.failH ("expected the two C1 variants of the bank, found " ++ show variants))
  forM_ rows $ \row -> forM_ variants $ \variant -> do
    let originals = [evidence | evidence <- rowEvidence row, evidenceImage evidence == Just bank, not (own row evidence)]
        copies = [evidence | evidence <- rowEvidence row, evidenceImage evidence == Just variant, not (own row evidence)]
        expected = [evidence {evidenceImage = Just variant} | evidence <- originals]
    unless (null originals || copies == expected) (H.failH (show (rowId row) ++ ": " ++ show variant ++ "'s evidence is not the bank's with its image"))
    forM_ [evidence | evidence <- rowEvidence row, evidenceImage evidence == Just bank, own row evidence] $ \evidence ->
      unless (length [() | e <- rowEvidence row, evidenceImage e == Just variant, evidenceKind e == evidenceKind evidence] == if rowId row == ShimId "saclac-dispatched-retained-targets" then 0 else 1)
        (H.failH (show (rowId row) ++ ": " ++ show variant ++ " must declare its own " ++ show (evidenceKind evidence) ++ " evidence once"))
  let words' = M.fromList (entriesWords stock)
      declared = S.fromList [(continuationTarget c, continuationSite c) | c <- continuingGuards]
      pinned address word = unless (M.lookup address words' == Just word)
        (H.failH ("stock-entries.json pins " ++ maybe "no word" hexWord (M.lookup address words') ++ " at " ++ hexWord address ++ ", continuingGuards " ++ hexWord word))
  forM_ (bank : variants) $ \image -> do
    let continuations = S.fromList [(address, site) | row <- rows, evidence <- rowEvidence row, evidenceImage evidence == Just image, GuardContinuation address site <- evidenceCodeExceptions evidence]
        wanted = if image == bank then S.empty else declared
    unless (continuations == wanted) (H.failH (show image ++ " declares the guard continuations " ++ show (S.toList continuations) ++ ", continuingGuards " ++ show (S.toList wanted)))
  forM_ continuingGuards $ \c -> pinned (continuationTarget c) (continuationWord c) >> pinned (continuationSite c) (continuationSiteWord c)
  putStrLn ("c1-catalog: " ++ show (length variants) ++ " variants, " ++ show (length continuingGuards) ++ " continuations")
