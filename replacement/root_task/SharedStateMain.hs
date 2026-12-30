-- | Checks that every RAM word a retired stock unit's code shares with live stock code has a ruling, and that the
-- replacement's link bears the rulings out. FFBOOT is the replacement's parent, and LINK the path of its link without a
-- suffix. `--retired` gives the unit's address ranges, `--entry` the entries the replacement takes over or `--whole`
-- that it is linked over all of them, `--tables` the unit's own tables. With WORDS it also writes the shared words there.
module Main (main) where

import Control.Monad (unless)
import qualified Data.ByteString as B
import Data.List (isPrefixOf)
import Data.Word (Word32)
import Numeric (readHex, showHex)
import Replacement.RootTask.SharedState
import System.Environment (getArgs)
import System.Exit (exitFailure)

-- | Stock loader A, image 4, image 5 and image 6 in FFBOOT.
stockImages :: [(Int, Int)]
stockImages = [(0x40000, 0x50000), (0x61c400, 0x89ec00), (0xbf1a00, 0x1100000), (0x1100000, 0x1600000)]

-- | The spans of 4 KiB and more in those images that hold no function.
dataSpans :: [(Word32, Word32)]
dataSpans =
  [ (0x4da8c, 0x50000), (0x66ca8c, 0x66e404), (0x66e484, 0x66f508), (0x67ecf0, 0x681418)
  , (0x7748c4, 0x829d14), (0x871acc, 0x87378c), (0xbf1fd8, 0xbf3698), (0xcd0c78, 0xd0a238)
  , (0xda4d14, 0xda5edc), (0xe3a028, 0xe40424), (0xe4044c, 0xe42314), (0xe47290, 0xe4e008)
  , (0xe88f60, 0xe8d1ec), (0xea2964, 0xea9790), (0xecdf10, 0xecf734), (0xf107f0, 0xf14668)
  , (0xf56280, 0xf5e420), (0xf80850, 0xf87124), (0xfb8378, 0xfdb0d8), (0xfdbeac, 0xfdd22c)
  , (0x1009988, 0x1027890), (0x102a3d0, 0x102c8c8), (0x105cdbc, 0x105e550), (0x106f3e8, 0x10703e8)
  , (0x107bce4, 0x1083954), (0x108ded8, 0x10a8d08), (0x10af058, 0x10e21c4), (0x10e366c, 0x1100000)
  , (0x1109148, 0x110f960), (0x118360c, 0x1185b5c), (0x11ac598, 0x11c0004), (0x11cbaf4, 0x11cda48)
  , (0x11d0404, 0x11d24f4), (0x11dc39c, 0x11e003c), (0x12154b8, 0x121a73c), (0x125d330, 0x125f0f4)
  , (0x125f264, 0x1272178), (0x12b2cb0, 0x12d4474), (0x1327cbc, 0x132940c), (0x1334590, 0x1337248)
  , (0x134114c, 0x13437b4), (0x1370bf8, 0x137285c), (0x138ce8c, 0x138df14), (0x13ad0e4, 0x13ae8e4)
  , (0x13c7080, 0x13c8bb0), (0x13cdca4, 0x13ceca8), (0x140ae50, 0x140bf50), (0x1444918, 0x1460000) ]

-- | The unit the options name, and the arguments after them.
options :: [String] -> Maybe (Boundary, [String])
options arguments = case arguments of
  "--retired" : range : rest | Just r <- rangeOf range -> add (\unit -> unit { unitRanges = r : unitRanges unit }) rest
  "--entry" : entry : rest | Just a <- address entry -> add (\unit -> unit { replaced = case replaced unit of Entries es -> Entries (a : es); Whole -> Whole }) rest
  "--whole" : rest -> add (\unit -> unit { replaced = Whole }) rest
  "--tables" : range : rest | Just r <- rangeOf range -> add (\unit -> unit { ownTables = r : ownTables unit }) rest
  first : _ | "--" `isPrefixOf` first -> Nothing
  _ -> Just (Boundary [] (Entries []) [], arguments)
  where
    add change rest = (\(unit, others) -> (change unit, others)) <$> options rest
    rangeOf text = case break (== '-') text of
      (from, _ : to) -> (,) <$> address from <*> address to >>= \(low, high) -> if low < high then Just (low, high) else Nothing
      _ -> Nothing
    address text = case readHex (drop 2 text) of
      [(a, "")] | "0x" `isPrefixOf` text -> Just a
      _ -> Nothing

main :: IO ()
main = getArgs >>= \arguments -> case options arguments of
  Just (unit@Boundary { unitRanges = _ : _ }, boot : link : rulings : rest) | length rest <= 1 -> do
    image <- B.readFile boot
    names <- (if replaced unit == Whole then cachedNames else id) <$> (named <$> B.readFile (link ++ ".bin") <*> readFile (link ++ ".disasm"))
    rows <- either fail pure . parseRulings =<< readFile rulings
    let (shared, stockMissed) = sharedWords (code [(fromIntegral from, B.take (to - from) (B.drop from image)) | (from, to) <- stockImages] dataSpans) unit names
        missed = stockMissed ++ unplacedIn names
        problems = violations rows names shared
    mapM_ (\out -> writeFile (out ++ ".unfollowed") (unlines [show (side u) ++ "\t" ++ show (form u) ++ "\t" ++ hex (site u) | u <- missed, side u /= LiveElsewhere])) rest
    mapM_ (\out -> writeFile out (unlines [hex (sharedAt w) ++ "\t" ++ show (sharing w) ++ "\t" ++ users (retiredUsers w) ++ "\t" ++ users (liveUsers w) | w <- shared])) rest
    mapM_ putStrLn problems
    mapM_ putStrLn [show who ++ concat ["  " ++ show how ++ " " ++ show n | how <- [minBound .. maxBound], let n = length [() | u <- missed, side u == who, form u == how], n > 0] | who <- [minBound .. maxBound]]
    putStrLn (show (length shared) ++ " shared words, " ++ show (length problems) ++ " problems")
    unless (null problems) exitFailure
  _ -> fail "usage: check-shared-state --retired FROM-TO... (--whole | [--entry ADDRESS]...) [--tables FROM-TO]... FFBOOT LINK RULINGS [WORDS]"
  where
    hex a = "0x" ++ showHex a ""
    users = unwords . map hex . take 8
