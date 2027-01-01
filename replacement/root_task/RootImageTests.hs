-- | `rootChanges` on a synthetic FFBOOT: the interrupt exit writes every status bit but A back and counts an interrupted
-- IT block, and each step publishes its own words.
module Main (main) where

import qualified A32
import Control.Monad (unless)
import Data.Bits (complement, shiftR, (.&.))
import qualified Data.ByteString as B
import Data.Either (isLeft)
import Data.List (sortOn)
import Data.Word (Word32)
import Replacement.RootTask.NandGuards (Change (..))
import Replacement.RootTask.RootImage
import Replacement.RootTask.WitnessPlacement (trapFill, witnessRetiredRuns)
import System.Exit (exitFailure)

image :: [(Word32, [Word32])] -> B.ByteString
image parts = B.concat (go 0 (sortOn fst parts))
  where
    size = 0x1040000
    go at [] = [B.replicate (size - at) 0]
    go at ((address, ws) : rest) =
      B.replicate (fromIntegral address - at) 0 : B.concat (map le ws) : go (fromIntegral address + 4 * length ws) rest
    le word = B.pack [fromIntegral (word `shiftR` place) | place <- [0, 8, 16, 24]]

stock :: [(Word32, [Word32])]
stock = [(low, replicate (fromIntegral (high - low) `div` 4) trapFill) | (low, high) <- witnessRetiredRuns]
  ++ [ (0x40360, [0xe169f001]), (0x437a4, [0xe8bd0ff0]), (0xef8d1c, [0xebe0b42d]), (0xef8d48, [0xeb03c5ae])
     , (0xf01bc8, [0xe92d48f0]), (0xefcb88, [0xe92d4800]), (0xefca6c, [0xe92d4ff0])
     , (classWords, replicate 103 1), (tickLeave, [0xeafffffe]) ]

-- | Stock's core class table, and core 1's tick callback's last word, here a branch to itself.
classWords, tickLeave :: Word32
classWords = 0x7cad9c
tickLeave = 0xd0b58

symbols :: [(String, Word32)]
symbols = zip
  [ "xm1_root_create_task_bridge", "xm1_root_start_soak", "xm1_root_count_return", "xm1_root_count_resume"
  , "xm1_saclac_driver_bridge", "xm1_saclac_router_entry_bridge", "xm1_saclac_dispatch_entry_bridge" ] [0xb39000, 0xb39010 ..]

changesOf :: Step -> ExitForm -> [(Word32, [Word32])] -> Either String [Change]
changesOf step form parts = snd <$> rootChanges step form (\name -> maybe (Left name) Right (lookup name symbols)) (image parts)

-- | From 0x40360 with r1 the saved status: the status written and the address the exit continues at.
exit :: [Change] -> Word32 -> Maybe (Word32, Word32)
exit changes = go (8 :: Int) 0x40360 Nothing False
  where
    go 0 _ _ _ _ = Nothing
    go steps pc written zero status = case lookup pc [(changeAddress change, changeNew change) | change <- changes] of
      Nothing -> (\word -> (word, pc)) <$> written
      Just word -> case A32.decode pc word of
        A32.Branch (A32.Cond condition) False target | condition == 14 || (condition == 0 && zero) -> go (steps - 1) target written zero status
        A32.Branch (A32.Cond 0) False _ -> go (steps - 1) (pc + 4) written zero status
        A32.DataProcessing (A32.Cond 14) A32.BIC False (A32.Reg 1) (A32.Reg 1) (A32.Immediate bits) -> go (steps - 1) (pc + 4) written zero (status .&. complement bits)
        A32.DataProcessing (A32.Cond condition) A32.TST _ _ (A32.Reg 1) (A32.Immediate bits)
          | condition == 14 || (condition == 0 && zero) -> go (steps - 1) (pc + 4) written (status .&. bits == 0) status
          | condition == 0 -> go (steps - 1) (pc + 4) written zero status
        _ | word == 0xe16ff001 -> go (steps - 1) (pc + 4) (Just status) zero status
        _ -> Nothing

main :: IO ()
main = do
  let sites step form = map changeAddress <$> changesOf step form stock
      entries = [0xefca6c, 0xefcb88, 0xf01bc8]
      without address = [part | part@(at, _) <- stock, at /= address]
      -- Thumb with IRQ enabled, GE set and A set by the entry; then the same inside an IT block, by each part of IT.
      plain = 0x600f0133
      results = either (const []) (\changes -> map (exit changes) [plain, plain + 0x06001000, plain + 0x00000800, plain + 0x02000000]) (changesOf Soak RestoringExit stock)
      leaves = (\changes -> [branch changes tickLeave, branch changes (exitStub - 4)]) <$> changesOf Soak RestoringExit stock
      branch changes at = lookup at [(changeAddress c, changeNew c) | c <- changes] >>= \word -> case A32.decode at word of
        A32.Branch (A32.Cond 14) link target -> Just (target, link)
        _ -> Nothing
      failures =
        [ "the exit writes and continues at " ++ show results
        | results /= [Just (0x600f0033, 0x40364), Just (0x660f1033, 0xb39020), Just (0x600f0833, 0xb39020), Just (0x620f0033, 0xb39020)] ]
        ++ ["core 1's tick leaves by " ++ show leaves | leaves /= Right [Just (core1Stub, False), Just (tickLeave, False)]]
        ++ ["a task of Root on core 1 was admitted" | not (isLeft (changesOf Soak RestoringExit ((classWords, replicate 46 1 ++ [2] ++ replicate 56 1) : without classWords)))]
        ++ ["the soak publishes an entry of Task 43" | either (const True) (any (`elem` entries)) (sites Soak RestoringExit)]
        ++ ["the owned step lacks an entry of Task 43" | either (const True) (\at -> not (all (`elem` at) entries)) (sites Owned RestoringExit)]
        ++ ["the step without the soak differs from the owned step in more than its start"
           | (filter (/= 0xef8d48) <$> sites Owned RestoringExit) /= sites OwnedAlone RestoringExit || either (const True) (elem 0xef8d48) (sites OwnedAlone RestoringExit)]
        ++ ["the control changes the interrupt exit" | either (const True) (elem 0x40360) (sites Soak StockExit)]
        ++ ["a site without its stock word was admitted" | not (isLeft (changesOf Soak RestoringExit (without 0xef8d48)))]
        ++ ["a stub over words that are not the trap fill was admitted" | not (isLeft (changesOf Soak RestoringExit (without 0x4b41c)))]
        ++ ["the update of a " ++ show step ++ " image differs from staging the later link" | step <- [Owned, OwnedAlone]
           , let updated = staged step oldLink >>= \boot -> foldl put boot <$> rootUpdate oldLink newLink boot
           , isLeft updated || updated /= staged step newLink]
        ++ ["a link's shot was read wrongly" | (name, wanted) <- [("none   ", NoShot), ("camera ", CameraShot), ("emulate", EmulatorShot)]
           , shotOf (shotLink name True) /= Right wanted]
        ++ ["stock's words in a " ++ show shot ++ " image became " ++ show found
           | (shot, words', wanted) <- [(NoShot, shotStock, Just []), (CameraShot, shotStock, Just shotOwned), (EmulatorShot, shotStock, Just shotOwned)
               , (CameraShot, shotOwned, Just []), (CameraShot, (0xefbf58, 0) : drop 1 shotStock, Nothing)
               , (CameraShot, shotStock ++ [(0x403b4, 0xe3001800), (0x403c0, 0xe3471000)], Just (take 1 shotOwned))
               , (CameraShot, shotStock ++ [(0x403b4, 0xe3001800)], Just shotOwned)]
           , let found = either (const Nothing) (Just . map (\change -> (changeAddress change, changeNew change)))
                   (shotChanges shot (image [(at, [word]) | (at, word) <- words']))
           , found /= wanted]
        ++ ["a link that takes a shot without the hold was admitted" | not (isLeft (shotOf (shotLink "camera " False)))]
        ++ ["a link that names no source was admitted" | not (isLeft (shotOf (shotLink "?" True)))]
        ++ ["a twin's differences were read as " ++ show found
           | let found = twinDifferences twinRecord bodyLink twinLink (twinImage bodyLink id) (twinImage twinLink id)
           , found /= Right [("shot table", imageStart + 8, imageStart + 9), ("shot marker", imageStart + 0x168 + 9, imageStart + 0x168 + 16)]]
        ++ ["a twin's record was not told from its table"
           | let resealed = B.pack [if at >= twinRecord + 12 && at < twinRecord + 20 then 1 else byte | (at, byte) <- zip [0 ..] (B.unpack (twinImage twinLink id))]
           , (map (\(name, _, _) -> name) <$> twinDifferences twinRecord bodyLink twinLink (twinImage bodyLink id) resealed)
               /= Right ["shot table", "shot marker", "body checksum", "build id"]]
        ++ ["a twin with another byte changed was admitted" | not (isLeft (twinDifferences twinRecord bodyLink twinLink (twinImage bodyLink id) (twinImage twinLink (B.map (+ 1)))))]
        ++ ["two links for the camera were admitted as twins" | not (isLeft (twinDifferences twinRecord bodyLink bodyLink (twinImage bodyLink id) (twinImage bodyLink id)))]
        ++ ["the refused bytes are " ++ show refused | let refused = refusedBytes <$> shotTable bodyLink <*> shotTable twinLink, refused /= Right [0]]
        ++ ["an image with another link was updated" | not (isLeft (staged Owned newLink >>= rootUpdate oldLink newLink))]
      linkOf byte size shift =
        ( B.replicate (fromIntegral size) byte
        , \name -> if name == "__root_end" then Right (imageStart + size) else maybe (Left name) (Right . (+ shift)) (lookup name symbols) )
      shotLink name counts =
        ( B.replicate 8 0 <> B.pack (map (fromIntegral . fromEnum) ("XM1:shot=" ++ name)) <> B.replicate 16 0
            <> B.pack (if counts then [0xb0, 0x19, 0xbf, 0] else [0, 0, 0, 0])
        , \symbol -> maybe (Left symbol) Right (lookup symbol [("XM1_ROOT_SHOT_SOURCE", imageStart + 8), ("XM1_ROOT_LIVE_VIEW_HOLDS", 0xbf19b0)]) )
      -- The table at +8, its first byte the request's, then the marker and the hold's word.
      tableLink first name =
        ( B.concat [B.replicate 8 0, B.singleton first, B.replicate 351 0, B.pack (map (fromIntegral . fromEnum) ("XM1:shot=" ++ name)), B.pack [0xb0, 0x19, 0xbf, 0]]
        , \symbol -> maybe (Left symbol) Right (lookup symbol [("XM1_ROOT_SHOT_TABLE", imageStart + 8), ("XM1_ROOT_SHOT_SOURCE", imageStart + 0x168), ("XM1_ROOT_LIVE_VIEW_HOLDS", 0xbf19b0)]) )
      shotStock = [(0xefbf58, 0xe92d4ff0), (0x1964, 0xe2477c02), (0x1978, 0xe2477c02)]
      shotOwned = [(0xefbf58, trapFill), (0x1964, 0xe2477c03), (0x1978, 0xe2477c01)]
      twinRecord = imageStart - 0x20
      bodyLink = tableLink 5 "camera "
      twinLink = tableLink 6 "emulate"
      twinImage (link, _) change = B.replicate (fromIntegral imageStart) 0 <> link <> change (B.replicate 8 0)
      oldLink = linkOf 1 0x60 0
      newLink = linkOf 2 0x40 8
      staged step (bytes, symbol) = do
        let boot = image stock
        changes <- snd <$> rootChanges step RestoringExit symbol boot
        pure (foldl put (let (before, after) = B.splitAt (fromIntegral imageStart) boot in B.concat [before, bytes, B.drop (B.length bytes) after]) changes)
      put boot change = let (before, after) = B.splitAt (fromIntegral (changeAddress change)) boot in
        B.concat [before, B.pack [fromIntegral (changeNew change `shiftR` place) | place <- [0, 8, 16, 24]], B.drop 4 after]
  mapM_ putStrLn failures
  unless (null failures) exitFailure
  putStrLn "root image words: ok"
