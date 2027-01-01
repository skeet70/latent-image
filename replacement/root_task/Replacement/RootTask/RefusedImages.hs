-- | Images and links that no stage takes as its parent, writes, or finds in a lineage.
module Replacement.RootTask.RefusedImages (refusal, refusals) where

import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C

-- | SHA-256 and the reason.
refusals :: [(String, String)]
refusals =
  [ (digest, "closed diagnostics that leave stock's NAND write at the switch-off without its opened record store")
  | digest <-
      [ "6953d57068e729de025d1e8ea60347f74f666ab4399e719f4f1ea07279d7ea00"
      , "919e629fc3ab05d074b2810e79dd95f58db85df16c203bbdf681cb67a4fa3ae4"
      , "3d2b0b5ff5be004d695579d5d29fe4e6b92ca370f3dfb1c4b736bae5ad31ca8d" ] ]
  <> [ (digest, "a lens control link without an entry at 0x76b6e8, which stock's lens task calls for request 0x4207")
     | digest <-
         [ "3f486908a7b7c905c9cb7c4b9d154bb6cdc0a2344b517a73f56cbec1b2f0e247"
         , "e90ebc8c269a95e1c484fbd375c828efbf56e6e686d9a685eb3420299fbfc1d9"
         , "edea6731cbcc93505c5493f1a66047c4c92ac4cb39866a5121fd1d3eff00e88d"
         , "4f282065e48a2b141a9939dde214c26337503b3aee9f8e22fed1d0c193d8db9f"
         , "8b36a250bb53389177069822d427aa979a81500c86cd661a6044abac1fb762cf"
         , "68182c59bbb3ee7ab1627e09ed6d5bf3b9a316bff132659071c2383fc45654fa" ] ]

-- | The first refusal among an image's digests and the receipts of its lineage.
refusal :: [String] -> [B.ByteString] -> Maybe (String, String)
refusal digests receipts = case [entry | entry@(digest, _) <- refusals, digest `elem` digests || any (C.pack digest `B.isInfixOf`) receipts] of
  entry : _ -> Just entry
  [] -> Nothing
